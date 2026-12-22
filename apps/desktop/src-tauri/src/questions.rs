//! The questions of a VPN sign-in. They belong to the VPN and not to a tab,
//! because several tabs can wait for the same one.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use harborterm_store::{Store, VpnProfile, keychain};
use harborterm_vpn::{Certificate, Field, FieldKind, Form, Prompt, Secret};
use serde::Serialize;
use tokio::sync::{oneshot, watch};

use crate::pane::Answer;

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
        fields: Vec<Input>,
        /// One of the fields is a password that stays the same.
        can_remember: bool,
        remembered: bool,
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
        let (sender, receiver) = oneshot::channel();
        {
            let mut waiting = self.lock();
            if waiting.sign_in != sign_in {
                return None;
            }
            waiting.last += 1;
            waiting.answer = Some(sender);
            let question = waiting.last;
            self.shown.send_replace(Some(Question { question, what }));
        }
        receiver.blocking_recv().ok().flatten()
    }
}

/// One sign-in. Its open question goes away with it.
pub struct SignIn {
    questions: Arc<Questions>,
    number: u64,
    learned: Arc<Mutex<Learned>>,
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
        }
    }

    pub fn prompt(&self, store: Arc<Store>, profile: VpnProfile) -> Box<dyn Prompt> {
        Box::new(Answers {
            questions: self.questions.clone(),
            number: self.number,
            learned: self.learned.clone(),
            store,
            profile,
            filled_in: Vec::new(),
            password_form: None,
        })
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
    store: Arc<Store>,
    profile: VpnProfile,
    /// The fields that got their answer without the person. When one of them
    /// comes back, the answer was wrong.
    filled_in: Vec<String>,
    password_form: Option<PasswordForm>,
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

    fn remember(&self, form: &Form, values: &[Secret]) {
        let mut learned = lock(&self.learned);
        let mut has_user = false;
        for (field, value) in form.fields.iter().zip(values) {
            match &field.kind {
                FieldKind::Choice(_) => learned.group = Some(value.to_string()),
                FieldKind::Text if !has_user => {
                    has_user = true;
                    learned.user = Some(value.to_string());
                }
                _ => {}
            }
        }
    }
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
        if form.error.is_none()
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
            value: match value {
                Some(value) if field.kind != FieldKind::Password => value.to_string(),
                _ => String::new(),
            },
        });
        let what = What::SignIn {
            message: form.message.clone().or_else(|| form.banner.clone()),
            problem: form.error.clone(),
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
}
