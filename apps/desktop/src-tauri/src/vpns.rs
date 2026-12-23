//! The VPNs of the person, and what the page can do with them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use harborterm_core::{Route, VpnScope, pick_route};
use harborterm_ssh::KnownHosts;
use harborterm_store::{Store, VpnProfile, keychain};
use harborterm_vpn::{Connection, Error, Gateway, Library, Options, Report, Stack, Vpn, connect};
use serde::Serialize;
use tauri::State;
use tauri::async_runtime::{spawn, spawn_blocking};
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::watch;

use crate::App;
use crate::dialer::Nearby;
use crate::pane::Answer;
use crate::questions::{Learned, Question, Questions, SignIn, keychain_name};
use crate::sharing::{PortReport, Sharing, Way};
use crate::web::Web;

/// How long a gateway may take to hear that we leave.
const GOODBYE: Duration = Duration::from_secs(2);

pub struct Vpns {
    pub(crate) store: Arc<Store>,
    pub(crate) known_hosts: Arc<KnownHosts>,
    pub(crate) nearby: Mutex<Nearby>,
    web: Arc<dyn Web>,
    live: Mutex<HashMap<i64, Arc<Live>>>,
    library: Mutex<Option<Arc<Library>>>,
    events: Mutex<Option<Channel<InvokeResponseBody>>>,
    /// The ones that connect when the app starts have had their turn.
    has_started: AtomicBool,
}

/// One saved VPN, on or off.
pub(crate) struct Live {
    id: i64,
    vpn: Vpn,
    questions: Arc<Questions>,
    /// The gateway has answered during the last sign-in.
    was_reached: AtomicBool,
    sharing: tokio::sync::Mutex<Sharing>,
    ports: watch::Sender<Vec<PortReport>>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Event<'a> {
    Vpn {
        vpn: i64,
        report: &'a Report,
        question: Option<&'a Question>,
        ports: &'a [PortReport],
    },
    /// The app has learned something, so the list is out of date.
    Changed,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn options(profile: &VpnProfile) -> Options {
    Options {
        reconnect: profile.reconnect,
        stay_active: profile.stay_active,
    }
}

impl Vpns {
    pub fn new(store: Arc<Store>, known_hosts: Arc<KnownHosts>, web: Arc<dyn Web>) -> Self {
        Self {
            store,
            known_hosts,
            nearby: Mutex::default(),
            web,
            live: Mutex::default(),
            library: Mutex::default(),
            events: Mutex::default(),
            has_started: AtomicBool::new(false),
        }
    }

    pub(crate) fn scopes(&self) -> Vec<(i64, VpnScope)> {
        // Without the list, every host goes directly.
        let vpns = self.store.vpns().unwrap_or_default();
        vpns.iter()
            .filter_map(|vpn| Some((vpn.id?, vpn.scope())))
            .collect()
    }

    pub(crate) fn live(self: &Arc<Self>, profile: &VpnProfile) -> Option<Arc<Live>> {
        let id = profile.id?;
        let mut live = lock(&self.live);
        let live = live.entry(id).or_insert_with(|| {
            let live = Arc::new(Live {
                id,
                vpn: Vpn::new(options(profile)),
                questions: Arc::default(),
                was_reached: AtomicBool::new(false),
                sharing: Default::default(),
                ports: Default::default(),
            });
            spawn(follow(Arc::downgrade(self), live.clone()));
            live
        });
        Some(live.clone())
    }

    pub(crate) fn find(&self, id: i64) -> Option<Arc<Live>> {
        lock(&self.live).get(&id).cloned()
    }

    fn send(&self, event: &Event<'_>) {
        send(&lock(&self.events), event);
    }

    fn show(&self, live: &Live) {
        // The lock keeps the order: what goes out last is the newest.
        let events = lock(&self.events);
        let (report, question) = (live.vpn.report(), live.questions.shown());
        let (report, question) = (report.borrow(), question.borrow());
        let event = Event::Vpn {
            vpn: live.id,
            report: &report,
            question: question.as_ref(),
            ports: &live.ports.borrow(),
        };
        send(&events, &event);
    }

    /// It can be missing now and be there later, so only a find is kept.
    async fn library(self: &Arc<Self>) -> Result<Arc<Library>, Error> {
        if let Some(library) = &*lock(&self.library) {
            return Ok(library.clone());
        }
        let load = || Library::load(&Library::find()?);
        let loaded = spawn_blocking(load).await;
        let library = loaded.map_err(|error| Error::Library(error.to_string()))??;
        Ok(lock(&self.library).insert(library).clone())
    }

    async fn sign_in(self: Arc<Self>, live: Arc<Live>) -> Result<Connection, Error> {
        live.was_reached.store(false, Ordering::Relaxed);
        let profile = self.store.vpn(live.id);
        let profile = profile.map_err(|error| Error::Gateway(error.to_string()))?;
        let library = self.library().await?;
        let gateway = Gateway {
            address: profile.gateway.clone(),
            protocol: profile.protocol,
        };
        let sign_in = SignIn::new(live.questions.clone());
        let prompt = sign_in.prompt(self.store.clone(), profile, self.web.clone());
        let result = tokio::select! {
            result = connect(library, &gateway, prompt) => result,
            () = sign_in.cancelled() => Err(Error::Cancelled),
        };
        let learned = sign_in.learned();
        live.was_reached
            .store(learned.was_reached, Ordering::Relaxed);
        if let Ok(connection) = &result {
            self.learn(live.id, &gateway, connection.network().scope(), learned);
        }
        result
    }

    fn learn(&self, id: i64, gateway: &Gateway, scope: VpnScope, learned: Learned) {
        let mut user = String::new();
        let saved = self.store.change_vpn(id, |profile| {
            profile.learned = scope;
            if let Some(user) = learned.user {
                profile.user = user;
            }
            if let Some(group) = learned.group {
                profile.group = group;
            }
            user.clone_from(&profile.user);
        });
        if saved.is_ok() {
            self.send(&Event::Changed);
        }
        if let Some(password) = learned.password {
            let name = keychain_name(&gateway.address, &user);
            // The app asks again next time when this does not work.
            spawn_blocking(move || match password {
                Some(password) => keychain::write(&name, &password),
                None => keychain::forget(&name),
            });
        }
    }

    /// The person has found out that this host is behind the VPN.
    pub(crate) fn add_host(&self, id: i64, host: &str) {
        let added = self.store.change_vpn(id, |profile| {
            // The sign-in may have told us already.
            let id = profile.id.unwrap_or_default();
            if pick_route(host, &[(id, profile.scope())]) == Route::Direct {
                profile.added.push(host.to_owned());
            }
        });
        // Without this, the app asks about the way again.
        if added.is_ok() {
            self.send(&Event::Changed);
        }
    }

    /// The network behind the VPN. Signs in when it is off.
    pub(crate) async fn connect(self: &Arc<Self>, live: &Arc<Live>) -> Result<Stack, Arc<Error>> {
        let start = || self.clone().sign_in(live.clone());
        live.vpn.connect(start).await
    }

    fn save(self: &Arc<Self>, mut profile: VpnProfile) -> Result<VpnProfile, String> {
        let text = |error: harborterm_store::Error| error.to_string();
        let old = match profile.id {
            Some(id) => Some(self.store.vpn(id).map_err(text)?),
            None => None,
        };
        // The page may not know yet what the last sign-in has shown. A new
        // gateway has another certificate and other networks.
        match &old {
            Some(old) if old.gateway == profile.gateway.trim() => {
                profile.certificate.clone_from(&old.certificate);
                profile.learned = old.learned.clone();
            }
            _ => {
                profile.certificate.clear();
                profile.learned = VpnScope::default();
            }
        }
        let profile = self.store.save_vpn(profile).map_err(text)?;
        if let Some(live) = self.live(&profile) {
            live.vpn.set_options(options(&profile));
            let vpns = self.clone();
            spawn(async move { vpns.share(&live).await });
        }
        if let Some(old) = old
            && (&old.gateway, &old.user) != (&profile.gateway, &profile.user)
        {
            forget_password(&old);
        }
        Ok(profile)
    }

    /// Opens the ports for other programs while the VPN is on.
    async fn share(self: &Arc<Self>, live: &Arc<Live>) {
        let mut sharing = live.sharing.lock().await;
        let is_on = live.stack().is_some();
        let profile = self.store.vpn(live.id).ok().filter(|_| is_on);
        let way = Arc::new(Way {
            vpns: Arc::downgrade(self),
            live: Arc::downgrade(live),
        });
        if let Some(ports) = sharing.set(profile.as_ref(), &way).await {
            live.ports.send_replace(ports);
        }
    }

    async fn delete(&self, id: i64) -> Result<(), String> {
        let live = lock(&self.live).remove(&id);
        if let Some(live) = live {
            live.vpn.disconnect().await;
        }
        if let Ok(profile) = self.store.vpn(id) {
            forget_password(&profile);
        }
        self.store.delete_vpn(id).map_err(|e| e.to_string())
    }

    /// Tells the page about every VPN, now and after every change.
    pub(crate) fn watch(self: &Arc<Self>, events: Channel<InvokeResponseBody>) {
        *lock(&self.events) = Some(events);
        let is_start = !self.has_started.swap(true, Ordering::Relaxed);
        for profile in self.store.vpns().unwrap_or_default() {
            let Some(live) = self.live(&profile) else {
                continue;
            };
            self.show(&live);
            if is_start && profile.at_start {
                self.switch_on(live, false);
            }
        }
    }

    /// Somebody has to wait for a sign-in, or it stops.
    fn switch_on(self: &Arc<Self>, live: Arc<Live>, again: bool) {
        let vpns = self.clone();
        spawn(async move {
            let start = || vpns.clone().sign_in(live.clone());
            // The report says how it went.
            let _ = if again {
                live.vpn.renew(start).await
            } else {
                live.vpn.connect(start).await
            };
        });
    }

    /// Signs off everywhere, so that no session stays open at a gateway.
    pub async fn close(&self) {
        let live: Vec<_> = lock(&self.live).drain().map(|(_, live)| live).collect();
        let goodbyes: Vec<_> = live
            .into_iter()
            .map(|live| tokio::spawn(async move { live.vpn.disconnect().await }))
            .collect();
        let all = async {
            for goodbye in goodbyes {
                let _ = goodbye.await;
            }
        };
        let _ = tokio::time::timeout(GOODBYE, all).await;
    }
}

impl Live {
    pub(crate) fn id(&self) -> i64 {
        self.id
    }

    pub(crate) fn stack(&self) -> Option<Stack> {
        self.vpn.stack()
    }

    pub(crate) fn takes_everything(&self) -> bool {
        let network = self.vpn.network();
        network.is_some_and(|network| network.is_everything())
    }

    pub(crate) fn was_switched_off(&self) -> bool {
        self.vpn.was_switched_off()
    }

    #[cfg(test)]
    pub(crate) fn ports(&self) -> watch::Receiver<Vec<PortReport>> {
        self.ports.subscribe()
    }

    pub(crate) async fn switch_off(&self) {
        self.vpn.disconnect().await;
    }

    pub(crate) fn answer(&self, question: u32, answer: Option<Answer>) {
        self.questions.answer(question, answer);
    }

    /// A new try would bring the same question or the same refusal.
    pub(crate) fn needs_person(&self, error: &Error) -> bool {
        self.was_reached.load(Ordering::Relaxed)
            || !matches!(
                error,
                Error::SignIn { .. } | Error::Tunnel(_) | Error::Io(_)
            )
    }
}

fn send(events: &Option<Channel<InvokeResponseBody>>, event: &Event<'_>) {
    // The page may already be gone. Nobody misses the event then.
    if let Some(events) = events
        && let Ok(json) = serde_json::to_string(event)
    {
        let _ = events.send(InvokeResponseBody::Json(json));
    }
}

fn forget_password(profile: &VpnProfile) {
    let name = keychain_name(&profile.gateway, &profile.user);
    spawn_blocking(move || keychain::forget(&name));
}

/// Shows every change until the VPN is deleted.
async fn follow(vpns: Weak<Vpns>, live: Arc<Live>) {
    let (mut report, mut question) = (live.vpn.report(), live.questions.shown());
    let mut ports = live.ports.subscribe();
    let live = Arc::downgrade(&live);
    loop {
        let changed = tokio::select! {
            changed = report.changed() => changed,
            changed = question.changed() => changed,
            changed = ports.changed() => changed,
        };
        let (Ok(()), Some(vpns), Some(live)) = (changed, vpns.upgrade(), live.upgrade()) else {
            return;
        };
        // All of them are about to be shown.
        report.mark_unchanged();
        question.mark_unchanged();
        ports.mark_unchanged();
        vpns.show(&live);
        vpns.share(&live).await;
    }
}

#[tauri::command]
pub fn list_vpns(app: State<'_, App>) -> Result<Vec<VpnProfile>, String> {
    app.vpns.store.vpns().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn save_vpn(app: State<'_, App>, vpn: VpnProfile) -> Result<VpnProfile, String> {
    app.vpns.save(vpn)
}

#[tauri::command]
pub async fn delete_vpn(app: State<'_, App>, id: i64) -> Result<(), String> {
    app.vpns.delete(id).await
}

#[tauri::command]
pub fn watch_vpns(app: State<'_, App>, events: Channel<InvokeResponseBody>) {
    app.vpns.watch(events);
}

/// `again` signs in although the VPN is on. The old session works until then.
#[tauri::command]
pub fn connect_vpn(app: State<'_, App>, id: i64, again: bool) {
    if let Some(live) = app.vpns.find(id) {
        app.vpns.switch_on(live, again);
    }
}

#[tauri::command]
pub async fn disconnect_vpn(app: State<'_, App>, id: i64) -> Result<(), String> {
    if let Some(live) = app.vpns.find(id) {
        live.switch_off().await;
    }
    Ok(())
}

/// No answer means that the person has cancelled.
#[tauri::command]
pub fn answer_vpn(app: State<'_, App>, id: i64, question: u32, answer: Option<Answer>) {
    if let Some(live) = app.vpns.find(id) {
        live.answer(question, answer);
    }
}
