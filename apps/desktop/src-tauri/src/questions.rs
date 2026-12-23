//! The questions of a VPN sign-in. They belong to the VPN and not to a tab,
//! because several tabs can wait for the same one.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use harborterm_store::{Store, VpnProfile, keychain};
use harborterm_vpn::{Certificate, Field, FieldKind, Form, Prompt, Protocol, Secret, SignInWindow};
use serde::Serialize;
use tauri::async_runtime::spawn;
use tokio::sync::{Notify, oneshot, watch};

use crate::pane::Answer;
use crate::web::{Opened, Web, web_address};

/// Holds the one question that waits for the person.
#[derive(Default)]
pub struct Questions {
    shown: watch::Sender<Option<Question>>,
    waiting: Mutex<Waiting>,
}

#[derive(Default)]
struct Waiting {
    /// The sign-in that may ask.
    sign_in: u64,
    last: u32,
    answer: Option<oneshot::Sender<Option<Answer>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Question {
    pub question: u32,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum What {
    Certificate {
        host: String,
        fingerprint: String,
        problem: String,
        /// The person has accepted another one before.
        has_changed: bool,
    },
    SignIn {
        message: Option<String>,
        problem: Option<String>,
        /// What the gateway did until the problem came.
        steps: Vec<String>,
        /// The group that the person has picked before.
        group: Option<String>,
        fields: Vec<Input>,
        /// One of the fields is a password that stays the same.
        can_remember: bool,
        remembered: bool,
    },
    /// The person signs in on a web page. An answer opens it once more.
    Web {
        host: String,
        /// The page is in a window of the app, and not in the browser.
        in_window: bool,
        /// Why the page did not open.
        problem: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Input {
    pub label: String,
    pub hidden: bool,
    /// Not empty means that the person picks one of these.
    pub choices: Vec<Pick>,
    /// Never a password.
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pick {
    pub name: String,
    pub label: String,
}

impl Questions {
    pub fn shown(&self) -> watch::Receiver<Option<Question>> {
        self.shown.subscribe()
    }

    /// An answer to an older question must never count for a newer one.
    pub fn answer(&self, question: u32, answer: Option<Answer>) {
        let mut waiting = self.lock();
        if waiting.last == question
            && let Some(sender) = waiting.answer.take()
        {
            self.shown.send_replace(None);
            let _ = sender.send(answer);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits on this thread until the person answers, or the sign-in is over.
    fn ask(&self, sign_in: u64, what: What) -> Option<Answer> {
        let answer = self.show(sign_in, what)?;
        answer.blocking_recv().ok().flatten()
    }

    /// Takes the place of the question before. The answer never comes when the
    /// sign-in goes on without it.
    fn show(&self, sign_in: u64, what: What) -> Option<oneshot::Receiver<Option<Answer>>> {
        let mut waiting = self.lock();
        if waiting.sign_in != sign_in {
            return None;
        }
        let (sender, receiver) = oneshot::channel();
        waiting.last += 1;
        waiting.answer = Some(sender);
        let question = waiting.last;
        self.shown.send_replace(Some(Question { question, what }));
        Some(receiver)
    }
}

/// One sign-in. Its open question goes away with it.
pub struct SignIn {
    questions: Arc<Questions>,
    number: u64,
    learned: Arc<Mutex<Learned>>,
    cancelled: Arc<Notify>,
}

/// What a sign-in has shown, for the next one.
#[derive(Debug, Default)]
pub struct Learned {
    /// The gateway has answered. A new try would ask the same again.
    pub was_reached: bool,
    pub user: Option<String>,
    pub group: Option<String>,
    /// The password, unless the person wants the app to forget it.
    pub password: Option<Option<Secret>>,
}

impl SignIn {
    pub fn new(questions: Arc<Questions>) -> Self {
        let number = {
            let mut waiting = questions.lock();
            waiting.sign_in += 1;
            waiting.answer = None;
            questions.shown.send_replace(None);
            waiting.sign_in
        };
        Self {
            questions,
            number,
            learned: Arc::default(),
            cancelled: Arc::default(),
        }
    }

    pub fn prompt(
        &self,
        store: Arc<Store>,
        profile: VpnProfile,
        web: Arc<dyn Web>,
    ) -> Box<dyn Prompt> {
        Box::new(Answers {
            questions: self.questions.clone(),
            number: self.number,
            learned: self.learned.clone(),
            cancelled: self.cancelled.clone(),
            store,
            profile,
            web,
            filled_in: Vec::new(),
            password_form: None,
            group: None,
        })
    }

    /// Waits until the person gives up a sign-in that asks them nothing, because
    /// it waits for a web page.
    pub async fn cancelled(&self) {
        self.cancelled.notified().await;
    }

    pub fn learned(&self) -> Learned {
        std::mem::take(&mut *lock(&self.learned))
    }
}

impl Drop for SignIn {
    fn drop(&mut self) {
        let mut waiting = self.questions.lock();
        if waiting.sign_in == self.number {
            // Its thread may still run for a moment, but asks nothing any more.
            waiting.sign_in += 1;
            waiting.answer = None;
            self.questions.shown.send_replace(None);
        }
    }
}

fn lock(learned: &Mutex<Learned>) -> MutexGuard<'_, Learned> {
    learned.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The person can see this name in the keychain of the system. A password never
/// goes to another gateway or another user, because both are part of it.
pub fn keychain_name(gateway: &str, user: &str) -> String {
    match user {
        "" => format!("VPN {gateway}"),
        user => format!("VPN {user}@{gateway}"),
    }
}

struct Answers {
    questions: Arc<Questions>,
    number: u64,
    learned: Arc<Mutex<Learned>>,
    cancelled: Arc<Notify>,
    store: Arc<Store>,
    profile: VpnProfile,
    web: Arc<dyn Web>,
    /// The fields that got their answer without the person. When one of them
    /// comes back, the answer was wrong.
    filled_in: Vec<String>,
    password_form: Option<PasswordForm>,
    /// The name of the group that the person sees.
    group: Option<String>,
}

/// The form that asks for the password that stays the same. A later one asks
/// for a code that works only once.
#[derive(PartialEq)]
struct PasswordForm {
    message: Option<String>,
    fields: Vec<String>,
}

impl Answers {
    /// The place of the lasting password in this form.
    fn password_field(&mut self, form: &Form) -> Option<usize> {
        let hidden = |field: &Field| field.kind == FieldKind::Password;
        let place = form.fields.iter().position(hidden)?;
        let this = PasswordForm {
            message: form.message.clone(),
            fields: form.fields.iter().map(|field| field.name.clone()).collect(),
        };
        let Some(first) = &self.password_form else {
            self.password_form = Some(this);
            return Some(place);
        };
        let is_again =
            first.fields == this.fields && (form.error.is_some() || first.message == this.message);
        is_again.then_some(place)
    }

    fn remember(&mut self, form: &Form, values: &[Secret]) {
        let mut learned = lock(&self.learned);
        let mut has_user = false;
        for (field, value) in form.fields.iter().zip(values) {
            match &field.kind {
                FieldKind::Choice(choices) => {
                    let mut choices = choices.iter();
                    let picked = choices.find(|choice| choice.name == **value);
                    self.group = picked.map(|choice| choice.label.clone());
                    learned.group = Some(value.to_string());
                }
                FieldKind::Text if !has_user => {
                    has_user = true;
                    learned.user = Some(value.to_string());
                }
                _ => {}
            }
        }
    }
}

/// Shows the card of a web page until the sign-in goes on without it. `open`
/// opens the page once more, and returns what went wrong.
fn show_web_card(
    answers: &Answers,
    host: &str,
    in_window: bool,
    open: impl Fn() -> Option<String> + Send + 'static,
) {
    let (questions, number) = (answers.questions.clone(), answers.number);
    let (cancelled, host) = (answers.cancelled.clone(), host.to_owned());
    let show = move |problem| {
        let host = host.clone();
        let what = What::Web {
            host,
            in_window,
            problem,
        };
        questions.show(number, what)
    };
    let mut answer = show(None);
    spawn(async move {
        while let Some(waiting) = answer {
            match waiting.await {
                Ok(Some(_)) => answer = show(open()),
                Ok(None) => return cancelled.notify_one(),
                Err(_) => return,
            }
        }
    });
}

impl Prompt for Answers {
    fn accept_certificate(&mut self, certificate: &Certificate) -> bool {
        lock(&self.learned).was_reached = true;
        let known = &self.profile.certificate;
        if *known == certificate.fingerprint {
            return true;
        }
        let answer = self.questions.ask(
            self.number,
            What::Certificate {
                host: certificate.host.clone(),
                fingerprint: certificate.fingerprint.clone(),
                problem: certificate.problem.clone(),
                has_changed: !known.is_empty(),
            },
        );
        if answer.is_none() {
            return false;
        }
        self.profile.certificate = certificate.fingerprint.clone();
        if let Some(id) = self.profile.id {
            // Without this, the app only asks again the next time.
            let _ = self.store.change_vpn(id, |profile| {
                profile.certificate.clone_from(&certificate.fingerprint);
            });
        }
        true
    }

    fn fill_in(&mut self, form: &Form) -> Option<Vec<Secret>> {
        lock(&self.learned).was_reached = true;
        let password = self.password_field(form);
        let saved = password.and_then(|_| {
            let name = keychain_name(&self.profile.gateway, &self.profile.user);
            keychain::read(&name).map(Secret::new)
        });
        let mut has_user = false;
        let known: Vec<Option<Secret>> = form
            .fields
            .iter()
            .enumerate()
            .map(|(place, field)| match &field.kind {
                FieldKind::Password => saved.clone().filter(|_| password == Some(place)),
                FieldKind::Text => {
                    let is_user = !std::mem::replace(&mut has_user, true);
                    let user = &self.profile.user;
                    (is_user && !user.is_empty()).then(|| Secret::new(user.clone()))
                }
                FieldKind::Choice(choices) => {
                    let group = &self.profile.group;
                    let mut choices = choices.iter();
                    choices
                        .find(|choice| choice.name == *group || choice.label == *group)
                        .map(|choice| Secret::new(choice.name.clone()))
                }
            })
            .collect();

        let is_new = |field: &Field| !self.filled_in.contains(&field.name);
        // Without a field, the gateway can still have something to say.
        let is_silent = !form.fields.is_empty() || form.message.is_none();
        if form.error.is_none()
            && is_silent
            && form.fields.iter().all(is_new)
            && let Some(values) = known.iter().cloned().collect::<Option<Vec<_>>>()
        {
            let names = form.fields.iter().map(|field| field.name.clone());
            self.filled_in.extend(names);
            self.remember(form, &values);
            return Some(values);
        }

        let inputs = form.fields.iter().zip(&known).map(|(field, value)| Input {
            label: field.label.trim().trim_end_matches(':').to_owned(),
            hidden: field.kind == FieldKind::Password,
            choices: match &field.kind {
                FieldKind::Choice(choices) => choices
                    .iter()
                    .map(|choice| Pick {
                        name: choice.name.clone(),
                        label: choice.label.clone(),
                    })
                    .collect(),
                _ => Vec::new(),
            },
            value: match (&field.kind, value) {
                (FieldKind::Password, _) => String::new(),
                (_, Some(value)) => value.to_string(),
                (FieldKind::Choice(choices), None) => {
                    let mut choices = choices.iter();
                    let usual = choices.find(|choice| choice.is_usual);
                    usual.map(|usual| usual.name.clone()).unwrap_or_default()
                }
                _ => String::new(),
            },
        });
        let what = What::SignIn {
            message: form.message.clone().or_else(|| form.banner.clone()),
            problem: form.error.clone(),
            steps: form.steps.clone(),
            group: form.error.as_ref().and(self.group.clone()),
            fields: inputs.collect(),
            can_remember: password.is_some(),
            remembered: saved.is_some(),
        };
        let answer = self.questions.ask(self.number, what)?;
        let values: Vec<_> = answer.values.into_iter().map(Secret::new).collect();
        self.remember(form, &values);
        {
            // After a wrong password, nobody has to type the name again.
            let learned = lock(&self.learned);
            if let Some(user) = &learned.user {
                self.profile.user.clone_from(user);
            }
            if let Some(group) = &learned.group {
                self.profile.group.clone_from(group);
            }
        }
        if let Some(value) = password.and_then(|place| values.get(place)) {
            let keep = answer.remember.then(|| value.clone());
            // There is nothing to forget when nothing was saved.
            let is_change = keep.is_some() || saved.is_some();
            lock(&self.learned).password = is_change.then_some(keep);
        }
        Some(values)
    }

    fn open_browser(&mut self, address: &str) -> Result<(), String> {
        // A new try would open the page over and over.
        lock(&self.learned).was_reached = true;
        let address = web_address(address)?;
        self.web.open_browser(&address)?;
        let (web, host) = (self.web.clone(), address.clone());
        let host = host.host_str().unwrap_or_default();
        show_web_card(self, host, false, move || web.open_browser(&address).err());
        Ok(())
    }

    fn open_window(&mut self, address: &str) -> Result<Box<dyn SignInWindow>, String> {
        lock(&self.learned).was_reached = true;
        if self.profile.protocol == Protocol::GlobalProtect {
            // It hides the result in the headers of its last page, and the
            // window does not show us those.
            return Err("HarborTerm cannot do the web sign-in of GlobalProtect yet".into());
        }
        let address = web_address(address)?;
        let title = format!("Sign in to {}", self.profile.name);
        let Opened { window, show } = self.web.open_window(&address, &title)?;
        let host = address.host_str().unwrap_or_default();
        show_web_card(self, host, true, move || {
            show();
            None
        });
        Ok(window)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use harborterm_vpn::Choice;
    use tauri::Url;

    use super::*;

    struct NoWeb;

    impl Web for NoWeb {
        fn open_browser(&self, _: &Url) -> Result<(), String> {
            Err("there is no browser in a test".into())
        }

        fn open_window(&self, _: &Url, _: &str) -> Result<Opened, String> {
            Err("there is no window in a test".into())
        }
    }

    /// Fills in the forms one after the other. The person changes nothing.
    /// Returns what they saw, and what the gateway got for each form.
    fn sign_in(group: &str, forms: Vec<Form>) -> (Vec<What>, Vec<Vec<String>>) {
        let folder = tempfile::tempdir().unwrap();
        let store = Arc::new(Store::open(&folder.path().join("hosts.db")).unwrap());
        let profile = VpnProfile {
            group: group.into(),
            ..VpnProfile::default()
        };
        let questions = Arc::<Questions>::default();
        let sign_in = SignIn::new(questions.clone());
        let mut prompt = sign_in.prompt(store, profile, Arc::new(NoWeb));
        let gateway = std::thread::spawn(move || {
            let answers = forms.iter().map(|form| {
                let answer = prompt.fill_in(form).unwrap();
                answer.iter().map(|value| value.to_string()).collect()
            });
            answers.collect::<Vec<Vec<String>>>()
        });
        let mut seen = Vec::new();
        while !gateway.is_finished() {
            let shown = questions.shown().borrow().clone();
            let Some(Question { question, what }) = shown else {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            };
            let What::SignIn { fields, .. } = &what else {
                panic!("{what:?}")
            };
            let answer = Answer {
                values: fields.iter().map(|field| field.value.clone()).collect(),
                ..Answer::default()
            };
            seen.push(what);
            questions.answer(question, Some(answer));
        }
        (seen, gateway.join().unwrap())
    }

    fn groups() -> Form {
        let choice = |name: &str, is_usual| Choice {
            name: name.into(),
            label: format!("{name} group"),
            is_usual,
        };
        Form {
            fields: vec![Field {
                name: "group_list".into(),
                label: "GROUP:".into(),
                kind: FieldKind::Choice(vec![choice("guests", false), choice("staff", true)]),
            }],
            ..Form::default()
        }
    }

    #[test]
    fn the_usual_group_of_the_gateway_comes_first() {
        let (seen, answers) = sign_in("", vec![groups()]);
        assert_eq!((seen.len(), &answers), (1, &vec![vec!["staff".to_owned()]]));
        // Without a question, because the person has already named another one.
        let (seen, answers) = sign_in("guests", vec![groups()]);
        assert_eq!(
            (seen.len(), &answers),
            (0, &vec![vec!["guests".to_owned()]])
        );
    }

    #[test]
    fn a_refusal_shows_the_group_and_the_steps() {
        let refused = Form {
            error: Some("Login failed.".into()),
            steps: vec!["a step".into()],
            fields: vec![Field {
                name: "username".into(),
                label: "Username:".into(),
                kind: FieldKind::Text,
            }],
            ..Form::default()
        };
        let (seen, _) = sign_in("staff", vec![groups(), refused]);
        let [What::SignIn { steps, group, .. }] = seen.as_slice() else {
            panic!("{seen:?}")
        };
        assert_eq!(steps, &["a step"]);
        assert_eq!(group.as_deref(), Some("staff group"));
    }

    #[test]
    fn a_page_without_fields_is_not_sent_back_unseen() {
        let page = |message: Option<&str>| Form {
            message: message.map(Into::into),
            ..Form::default()
        };
        let (seen, answers) = sign_in("", vec![page(None), page(Some("Look at your phone"))]);
        assert_eq!((seen.len(), answers.len()), (1, 2));
    }
}
