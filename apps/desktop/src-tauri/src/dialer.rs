//! Picks the way to a host: directly, or through one of the VPNs.

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use harborterm_core::{Route, Way, pick_route};
use harborterm_ssh::{
    BoxFuture, Call, Cause, Choice, Dialer, Error, Line, Step, Unanswered, dial_directly,
    is_known_host,
};
use harborterm_vpn::{Stack, Surroundings};
use tokio::time::timeout;

use crate::vpns::{Live, Vpns, lock};

pub const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 20 });
/// After this, the person can say which VPN the host is behind.
const FIRST_PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 5 });
/// In the same building as the host, this is plenty.
const LOOK_AROUND: Duration = Duration::from_secs(1);

/// What we know about the network that the computer is on.
#[derive(Default)]
pub struct Nearby {
    surroundings: Option<Surroundings>,
    /// These VPNs are not needed here.
    vpns: HashSet<i64>,
    /// These hosts did not answer directly.
    not_here: HashSet<(String, u16)>,
}

impl Nearby {
    /// Another network makes everything unknown again.
    fn look(&mut self) -> &mut Self {
        let now = Surroundings::now();
        if self.surroundings != Some(now) {
            *self = Self {
                surroundings: Some(now),
                ..Self::default()
            };
        }
        self
    }
}

/// Every way that this computer has.
pub struct Ways(pub Arc<Vpns>);

impl Dialer for Ways {
    fn dial<'a>(&'a self, call: Call<'a>) -> BoxFuture<'a, Result<Line, Error>> {
        Box::pin(self.0.find_way(call))
    }
}

impl Vpns {
    async fn find_way(self: &Arc<Self>, call: Call<'_>) -> Result<Line, Error> {
        let (vpn, may_be_near) = match call.way {
            Way::Direct => return directly(&call, PATIENCE).await,
            Way::Vpn(id) => (Some(id), false),
            Way::Automatic => match pick_route(call.host, &self.scopes()) {
                Route::Vpn { id, .. } => (Some(id), true),
                Route::Direct => (None, false),
            },
        };
        // A deleted VPN is on nobody's way any more.
        let Some(live) = vpn.and_then(|id| self.live(&self.store.vpn(id).ok()?)) else {
            return self.directly_or_ask(&call).await;
        };
        let try_directly = may_be_near && live.stack().is_none();
        if try_directly && let Some(line) = self.is_near(&live, &call).await {
            return Ok(line);
        }
        self.through(&live, &call, try_directly).await
    }

    /// The host may be on this network as well, for example in the office. Only
    /// its saved key can show that, because the same address can belong to
    /// another computer here.
    async fn is_near(&self, live: &Live, call: &Call<'_>) -> Option<Line> {
        let vpn = live.id();
        let host = (call.host.to_owned(), call.port);
        let (was_near, was_not_here) = {
            let mut nearby = lock(&self.nearby);
            let nearby = nearby.look();
            (nearby.vpns.contains(&vpn), nearby.not_here.contains(&host))
        };
        if was_not_here {
            return None;
        }
        call.prompt.step(Step::TryDirectly { vpn });
        let is_near =
            was_near || is_known_host(call.host, call.port, &self.known_hosts, LOOK_AROUND).await;
        let line = match is_near {
            true => directly(call, FIRST_PATIENCE).await.ok(),
            false => None,
        };
        let mut nearby = lock(&self.nearby);
        let nearby = nearby.look();
        if line.is_some() {
            nearby.vpns.insert(vpn);
        } else {
            nearby.not_here.insert(host);
        }
        line
    }

    async fn through(
        self: &Arc<Self>,
        live: &Arc<Live>,
        call: &Call<'_>,
        tried_directly: bool,
    ) -> Result<Line, Error> {
        let vpn = live.id();
        let problem = |reason: String, needs_person| {
            let profile = self.store.vpn(vpn);
            Error::Vpn {
                vpn: profile.map(|profile| profile.name).unwrap_or_default(),
                reason,
                needs_person,
            }
        };
        let stack = match live.stack() {
            Some(stack) => stack,
            // Only the person switches it on again.
            None if call.cause == Cause::Retry && live.was_switched_off() => {
                return Err(problem("you have switched it off".into(), true));
            }
            None => {
                call.prompt.step(Step::WaitForVpn {
                    vpn,
                    tried_directly,
                });
                let connected = self.connect(live).await;
                connected.map_err(|error| problem(error.to_string(), live.needs_person(&error)))?
            }
        };
        let connecting = connect_inside(&stack, call.host, call.port);
        let stream = timeout(PATIENCE, connecting)
            .await
            .map_err(|_| Error::Timeout(call.host.to_owned()))??;
        Ok(Line {
            stream: Box::new(stream),
            is_patient: true,
            way: Step::Through { vpn },
        })
    }

    /// No VPN says that this host is behind it. When it does not answer, the
    /// person may know better.
    async fn directly_or_ask(self: &Arc<Self>, call: &Call<'_>) -> Result<Line, Error> {
        let has_vpns = self.store.vpns().is_ok_and(|vpns| !vpns.is_empty());
        if call.way != Way::Automatic || call.cause != Cause::Person || !has_vpns {
            return directly(call, PATIENCE).await;
        }
        let mut patience = FIRST_PATIENCE;
        loop {
            let error = match directly(call, patience).await {
                Err(error) if may_need_vpn(&error) => error,
                result => return result,
            };
            let question = Unanswered {
                host: call.host.to_owned(),
                problem: error.to_string(),
            };
            match call.prompt.choose_way(question).await {
                Choice::Stop => return Err(error),
                Choice::DirectlyAgain => patience = PATIENCE,
                Choice::Vpn(id) => {
                    let profile = self.store.vpn(id).map_err(|_| error)?;
                    let live = self.live(&profile).ok_or(Error::Cancelled)?;
                    let line = self.through(&live, call, true).await?;
                    self.add_host(id, call.host);
                    return Ok(line);
                }
            }
        }
    }
}

/// A host that refuses is there.
fn may_need_vpn(error: &Error) -> bool {
    matches!(error, Error::UnknownName(_) | Error::Timeout(_))
        || matches!(error, Error::Unreachable { refused: false, .. })
}

async fn directly(call: &Call<'_>, patience: Duration) -> Result<Line, Error> {
    dial_directly(call.host, call.port, patience).await
}

pub async fn connect_inside(
    stack: &Stack,
    host: &str,
    port: u16,
) -> Result<harborterm_vpn::TcpStream, Error> {
    let addresses = match host.parse::<IpAddr>() {
        Ok(address) => vec![address],
        Err(_) => find_name(stack, host).await?,
    };
    let mut last = Error::UnknownName(host.to_owned());
    for address in addresses {
        match stack.connect(SocketAddr::new(address, port)).await {
            Ok(stream) => return Ok(stream),
            Err(error) => last = Error::unreachable(host, port, &error),
        }
    }
    Err(last)
}

/// Asks inside the VPN first. A gateway without name servers leaves that to the
/// normal ones.
async fn find_name(stack: &Stack, host: &str) -> Result<Vec<IpAddr>, Error> {
    if let Ok(addresses) = stack.resolve(host).await
        && !addresses.is_empty()
    {
        return Ok(addresses);
    }
    let found = tokio::net::lookup_host((host, 0)).await;
    let found = found.map_err(|_| Error::UnknownName(host.to_owned()))?;
    Ok(found.map(|address| address.ip()).collect())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::Path;
    use std::sync::Mutex;

    use harborterm_core::HostAddress;
    use harborterm_ssh::{Direct, Form, HostKey, KnownHosts, Link, Prompt, Secret, Target};
    use harborterm_store::{Store, VpnProfile};
    use harborterm_test_ssh_server::TestServer;
    use harborterm_test_vpn_gateway::{
        HOST, Rules, TestGateway, USER, WebSignIn, sign_in_like_a_browser,
    };
    use tauri::Url;
    use tauri::ipc::{Channel, InvokeResponseBody};

    use super::*;
    use crate::pane::Answer;
    use crate::web::{Opened, Web};

    /// Somebody who wants to open a host, and picks this VPN for it when asked.
    #[derive(Default)]
    struct Person {
        choice: Option<i64>,
        steps: Mutex<Vec<Step>>,
        asked: Mutex<Vec<Unanswered>>,
    }

    impl Prompt for Person {
        fn accept_host_key(&self, _: HostKey) -> BoxFuture<'_, bool> {
            Box::pin(std::future::ready(true))
        }

        fn fill_in(&self, _: Form) -> BoxFuture<'_, Option<Vec<Secret>>> {
            Box::pin(std::future::ready(None))
        }

        fn choose_way(&self, question: Unanswered) -> BoxFuture<'_, Choice> {
            lock(&self.asked).push(question);
            Box::pin(std::future::ready(
                self.choice.map_or(Choice::Stop, Choice::Vpn),
            ))
        }

        fn step(&self, step: Step) {
            lock(&self.steps).push(step);
        }

        fn notice(&self, _: &str) {}
    }

    struct World {
        folder: tempfile::TempDir,
        gateway: TestGateway,
        host: TestServer,
        vpns: Arc<Vpns>,
        vpn: i64,
        browser: Arc<Browser>,
    }

    /// Shows a page at once, but the person only signs in on the second one.
    #[derive(Default)]
    struct Browser(Mutex<Vec<Url>>);

    impl Web for Browser {
        fn open_browser(&self, address: &Url) -> Result<(), String> {
            let mut pages = lock(&self.0);
            pages.push(address.clone());
            if pages.len() == 2 {
                let address = address.to_string();
                std::thread::spawn(move || sign_in_like_a_browser(&address, "correct").map(drop));
            }
            Ok(())
        }

        fn open_window(&self, _: &Url, _: &str) -> Result<Opened, String> {
            Err("there is no window in a test".into())
        }
    }

    impl World {
        /// `None` when this computer has no OpenConnect.
        async fn new(added: &[&str]) -> Option<Self> {
            Self::with(added, Rules::default()).await
        }

        async fn with(added: &[&str], rules: Rules) -> Option<Self> {
            if std::env::var_os("HARBORTERM_NEEDS_OPENCONNECT").is_none() {
                harborterm_vpn::Library::find().ok()?;
            }
            let folder = tempfile::tempdir().unwrap();
            let host = TestServer::start(0, Default::default()).await.unwrap();
            let rules = Rules {
                password: "correct".into(),
                ports: HashMap::from([(22, host.port())]),
                ..rules
            };
            let gateway = TestGateway::start(0, rules).await.unwrap();
            let store = Arc::new(Store::open(&folder.path().join("hosts.db")).unwrap());
            let profile = VpnProfile {
                name: "Office".into(),
                gateway: format!("https://127.0.0.1:{}", gateway.port()),
                user: USER.into(),
                certificate: gateway.fingerprint().into(),
                added: added.iter().map(ToString::to_string).collect(),
                ..VpnProfile::default()
            };
            let vpn = store.save_vpn(profile).unwrap().id.unwrap();
            let known_hosts = Arc::new(KnownHosts::new(folder.path().join("known"), None));
            let browser = Arc::<Browser>::default();
            let vpns = Arc::new(Vpns::new(store, known_hosts, browser.clone()));
            let world = Self {
                folder,
                gateway,
                host,
                vpns,
                vpn,
                browser,
            };
            world.answer_with("correct");
            Some(world)
        }

        /// Stands in for the page. Without a password, the person gives up.
        fn answer_with(&self, password: &'static str) {
            let vpns = Arc::downgrade(&self.vpns);
            let vpn = self.vpn;
            self.vpns.watch(Channel::new(move |event| {
                let InvokeResponseBody::Json(event) = event else {
                    return Ok(());
                };
                let event: serde_json::Value = serde_json::from_str(&event).unwrap();
                let question = &event["question"];
                if let Some(number) = question["question"].as_u64() {
                    if question["kind"] == "web" && number > 1 && !password.is_empty() {
                        // One click is enough to open the page again.
                        return Ok(());
                    }
                    let vpns = vpns.clone();
                    let answer = Answer {
                        values: vec![USER.into(), password.into()],
                        ..Answer::default()
                    };
                    tokio::spawn(async move {
                        let live = vpns.upgrade().and_then(|vpns| vpns.find(vpn)).unwrap();
                        let answer = (!password.is_empty()).then_some(answer);
                        live.answer(number as u32, answer);
                    });
                }
                Ok(())
            }));
        }

        async fn dial(
            &self,
            person: &Arc<Person>,
            host: &str,
            cause: Cause,
        ) -> Result<Line, Error> {
            let prompt: Arc<dyn Prompt> = person.clone();
            let call = Call {
                host,
                port: 22,
                way: Way::Automatic,
                cause,
                prompt: &prompt,
            };
            timeout(PATIENCE * 5, Ways(self.vpns.clone()).dial(call))
                .await
                .expect("the way takes forever")
        }
    }

    fn steps(person: &Person) -> Vec<Step> {
        std::mem::take(&mut lock(&person.steps))
    }

    async fn greeting(line: &mut Line) -> String {
        use tokio::io::AsyncReadExt;
        let mut text = [0; 8];
        line.stream.read_exact(&mut text).await.unwrap();
        String::from_utf8_lossy(&text).into_owned()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_host_behind_a_vpn_switches_it_on() {
        let Some(world) = World::new(&["198.18.77.0/24"]).await else {
            return;
        };
        let vpn = world.vpn;
        let person = Arc::<Person>::default();
        let host = HOST.to_string();
        let mut line = world.dial(&person, &host, Cause::Person).await.unwrap();
        assert!(line.is_patient);
        assert_eq!(line.way, Step::Through { vpn });
        assert_eq!(greeting(&mut line).await, "SSH-2.0-");
        let first = [
            Step::TryDirectly { vpn },
            Step::WaitForVpn {
                vpn,
                tried_directly: true,
            },
        ];
        assert_eq!(steps(&person), first);

        // The VPN is on now, and its own name server knows the host.
        let line = world.dial(&person, "db1.corp.test", Cause::Person).await;
        assert!(line.unwrap().is_patient);
        assert!(steps(&person).is_empty());
        assert_eq!(world.gateway.sign_ins(), 1);
        let learned = world.vpns.store.vpn(vpn).unwrap().learned;
        assert!(learned.domains.contains(&"corp.test".to_owned()));

        // Switched off, only the person brings it back.
        world.vpns.find(vpn).unwrap().switch_off().await;
        let refused = world.dial(&person, &host, Cause::Retry).await.err();
        assert!(refused.unwrap().needs_person());
        assert_eq!(world.gateway.sign_ins(), 1);
        world.dial(&person, &host, Cause::Person).await.unwrap();
        assert_eq!(world.gateway.sign_ins(), 2);
        // This computer is still on the same network, so there was no other
        // direct try.
        let again = Step::WaitForVpn {
            vpn,
            tried_directly: true,
        };
        assert_eq!(steps(&person), [again]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_person_shows_the_way_to_an_unknown_host() {
        // This gateway does not say what is behind it.
        let rules = Rules {
            silent: true,
            ..Rules::default()
        };
        let Some(world) = World::with(&[], rules).await else {
            return;
        };
        let vpn = world.vpn;
        let nobody = Arc::<Person>::default();
        let host = HOST.to_string();
        assert!(world.dial(&nobody, &host, Cause::Retry).await.is_err());
        assert!(lock(&nobody.asked).is_empty());

        let person = Arc::new(Person {
            choice: Some(vpn),
            ..Person::default()
        });
        world.dial(&person, &host, Cause::Person).await.unwrap();
        assert_eq!(lock(&person.asked).len(), 1);
        assert_eq!(world.vpns.store.vpn(vpn).unwrap().added, [&*host]);
        world.dial(&person, &host, Cause::Person).await.unwrap();
        assert_eq!(lock(&person.asked).len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn in_the_office_no_vpn_is_needed() {
        let Some(world) = World::new(&["127.0.0.0/8"]).await else {
            return;
        };
        let port = world.host.port();
        let person = Arc::<Person>::default();
        let prompt: Arc<dyn Prompt> = person.clone();
        // Somebody has connected before, so the key of the host is known.
        let address = format!("tester@127.0.0.1:{port}");
        let target = Target {
            address: HostAddress::parse(&address).unwrap(),
            command: None,
            keep_alive: Duration::ZERO,
            way: Way::Direct,
        };
        let known_hosts = world.vpns.known_hosts.clone();
        let link = Link::new(target, known_hosts, Arc::new(Direct));
        // Nobody knows the password, but the key comes first.
        let refused = link.connection(prompt.clone(), Cause::Person).await;
        assert!(refused.is_err());
        assert_eq!(steps(&person), [Step::Direct]);
        assert!(Path::exists(&world.folder.path().join("known")));

        let call = Call {
            host: "127.0.0.1",
            port,
            way: Way::Automatic,
            cause: Cause::Person,
            prompt: &prompt,
        };
        let line = Ways(world.vpns.clone()).dial(call).await.unwrap();
        assert_eq!((line.is_patient, line.way), (false, Step::Direct));
        assert_eq!(steps(&person), [Step::TryDirectly { vpn: world.vpn }]);
        assert_eq!(world.gateway.sign_ins(), 0);
    }

    /// What a program sees on a port of this computer.
    async fn hear(port: u16, send: &[u8], expected: &[u8]) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let heard = async {
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await?;
            stream.write_all(send).await?;
            let mut heard = vec![0; expected.len()];
            stream.read_exact(&mut heard).await?;
            std::io::Result::Ok(heard)
        };
        let heard = timeout(PATIENCE, heard).await.expect("no answer");
        assert_eq!(heard.unwrap(), expected);
    }

    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await;
        listener.unwrap().local_addr().unwrap().port()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn other_programs_can_use_the_vpn() {
        let Some(world) = World::new(&[]).await else {
            return;
        };
        let (forward, socks) = (free_port().await, free_port().await);
        let store = &world.vpns.store;
        let changed = store.change_vpn(world.vpn, |profile| {
            profile.socks = true;
            profile.socks_port = socks;
            profile.forwards = vec![harborterm_store::Forward {
                port: forward,
                host: "db1.corp.test".into(),
                host_port: 22,
            }];
        });
        let profile = changed.unwrap();
        let live = world.vpns.live(&profile).unwrap();
        world.vpns.connect(&live).await.unwrap();
        let mut ports = live.ports();
        let open = timeout(PATIENCE, ports.wait_for(|ports| ports.len() == 2)).await;
        let open = open.expect("no port is open").unwrap().clone();
        assert!(open.iter().all(|port| port.problem.is_none()), "{open:?}");

        hear(forward, b"", b"SSH-2.0-").await;
        let inside = [b"\x05\x01\0\x05\x01\0\x03\x0ddb1.corp.test", &[0, 22][..]].concat();
        let answer = b"\x05\0\x05\0\0\x01\0\0\0\0\0\0SSH-2.0-";
        hear(socks, &inside, answer).await;
        // This one is not behind the VPN.
        let port = world.host.port().to_be_bytes();
        let outside = [&b"\x05\x01\0\x05\x01\0\x01\x7f\0\0\x01"[..], &port].concat();
        hear(socks, &outside, answer).await;

        live.switch_off().await;
        let closed = timeout(PATIENCE, ports.wait_for(|ports| ports.is_empty())).await;
        closed.expect("the ports stay open").unwrap();
        let late = tokio::net::TcpStream::connect(("127.0.0.1", forward)).await;
        assert!(late.is_err());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_person_signs_in_with_the_browser() {
        let rules = Rules {
            web: Some(WebSignIn::Browser),
            ..Rules::default()
        };
        let Some(world) = World::with(&[], rules).await else {
            return;
        };
        let live = world.vpns.live(&world.vpns.store.vpn(world.vpn).unwrap());
        let live = live.unwrap();
        let connect = || timeout(PATIENCE, world.vpns.connect(&live));
        connect().await.expect("nobody signs in").unwrap();
        let pages = std::mem::take(&mut *lock(&world.browser.0));
        assert_eq!(pages.len(), 2, "the button opens the same page again");
        assert_eq!(pages[0], pages[1]);

        // Nothing in the library waits for this answer, but it still counts.
        live.switch_off().await;
        world.answer_with("");
        let result = connect().await.expect("the sign-in goes on");
        let error = result.err().unwrap();
        assert!(matches!(*error, harborterm_vpn::Error::Cancelled));
        assert!(live.needs_person(&error));
        assert_eq!(world.gateway.sign_ins(), 1);
    }
}
