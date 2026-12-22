//! Carries one shell or file browser to the page, and its questions to the
//! person.

use std::sync::{Mutex, MutexGuard, PoisonError};

use harborterm_core::address::Hop;
use harborterm_ssh::{
    Board, BoxFuture, Choice, Form, HostKey, Prompt, Screen, Secret, SecretId, Status, Step,
    Transfer, Unanswered,
};
use harborterm_store::keychain;
use serde::{Deserialize, Serialize};
use tauri::async_runtime::spawn_blocking;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::{Semaphore, oneshot};

/// Bytes on the way to the page. Without a limit, the output of a fast host
/// would pile up in memory, and Ctrl+C would come too late.
const ON_THE_WAY: usize = 1 << 20;

pub struct Pane {
    events: Channel<InvokeResponseBody>,
    room: Semaphore,
    question: Mutex<Question>,
    /// What to keep or forget once the sign-in has worked.
    remember: Mutex<Vec<(SecretId, Option<Secret>)>>,
}

#[derive(Default)]
struct Question {
    last: u32,
    answer: Option<oneshot::Sender<Option<Answer>>>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Answer {
    /// One for each field. A host key has none.
    pub values: Vec<String>,
    pub remember: bool,
    /// Only for the question about the way.
    pub way: Option<Choice>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
enum Event {
    Status {
        status: Status,
    },
    Notice {
        text: String,
    },
    HostKey {
        question: u32,
        key: HostKey,
    },
    Form {
        question: u32,
        form: Form,
        remembered: bool,
    },
    /// No VPN is known to lead to this host, and it does not answer.
    Unanswered {
        question: u32,
        unanswered: Unanswered,
    },
    Step {
        step: Step,
    },
    Transfer {
        transfer: Transfer,
    },
    TransferGone {
        id: u32,
    },
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Pane {
    pub fn new(events: Channel<InvokeResponseBody>) -> Self {
        Self {
            events,
            room: Semaphore::new(ON_THE_WAY),
            question: Mutex::default(),
            remember: Mutex::default(),
        }
    }

    pub fn was_shown(&self, bytes: usize) {
        self.room.add_permits(bytes.min(ON_THE_WAY));
    }

    /// An answer to an older question must never count for a newer one.
    pub fn answer(&self, question: u32, answer: Option<Answer>) {
        let mut current = lock(&self.question);
        if current.last == question
            && let Some(sender) = current.answer.take()
        {
            let _ = sender.send(answer);
        }
    }

    async fn ask(&self, event: impl FnOnce(u32) -> Event) -> Option<Answer> {
        let (sender, receiver) = oneshot::channel();
        let question = {
            let mut current = lock(&self.question);
            current.last += 1;
            current.answer = Some(sender);
            current.last
        };
        send(&self.events, &event(question));
        receiver.await.ok().flatten()
    }

    /// A file browser has no status of its own.
    pub fn signed_in(&self, worked: bool) {
        if worked {
            self.keep_secrets();
        } else {
            lock(&self.remember).clear();
        }
    }

    fn keep_secrets(&self) {
        let secrets = std::mem::take(&mut *lock(&self.remember));
        if secrets.is_empty() {
            return;
        }
        let events = self.events.clone();
        spawn_blocking(move || {
            for (id, secret) in secrets {
                let name = keychain_name(&id);
                let done = match secret {
                    Some(secret) => keychain::write(&name, &secret),
                    None => keychain::forget(&name),
                };
                if let Err(error) = done {
                    let text = format!("The saved password could not be changed: {error}\n");
                    send(&events, &Event::Notice { text });
                }
            }
        });
    }
}

/// The page may already be gone. Nobody misses the event then.
fn send(events: &Channel<InvokeResponseBody>, event: &Event) {
    if let Ok(json) = serde_json::to_string(event) {
        let _ = events.send(InvokeResponseBody::Json(json));
    }
}

/// The person can see this name in the keychain of the system.
fn keychain_name(id: &SecretId) -> String {
    match id {
        SecretId::Password { user, host, port } => Hop {
            user: Some(user.clone()),
            host: host.clone(),
            port: *port,
        }
        .to_string(),
        SecretId::Passphrase { file } => format!("key {file}"),
    }
}

impl Prompt for Pane {
    fn accept_host_key(&self, key: HostKey) -> BoxFuture<'_, bool> {
        Box::pin(async move {
            let answer = self.ask(|question| Event::HostKey { question, key }).await;
            answer.is_some()
        })
    }

    fn fill_in(&self, form: Form) -> BoxFuture<'_, Option<Vec<Secret>>> {
        Box::pin(async move {
            let secret = form.secret.clone();
            let saved = match secret.as_ref().map(keychain_name) {
                Some(name) => spawn_blocking(move || keychain::read(&name)).await.ok()?,
                None => None,
            };
            let remembered = saved.is_some();
            if form.problem.is_none()
                && let Some(saved) = saved
            {
                return Some(vec![Secret::new(saved)]);
            }
            let ask = |question| Event::Form {
                question,
                form,
                remembered,
            };
            let Answer {
                values, remember, ..
            } = self.ask(ask).await?;
            let values: Vec<_> = values.into_iter().map(Secret::new).collect();
            if let (Some(id), [value]) = (secret, values.as_slice()) {
                let mut list = lock(&self.remember);
                list.retain(|(old, _)| *old != id);
                if remember || remembered {
                    list.push((id, remember.then(|| value.clone())));
                }
            }
            Some(values)
        })
    }

    fn choose_way(&self, unanswered: Unanswered) -> BoxFuture<'_, Choice> {
        Box::pin(async move {
            let ask = |question| Event::Unanswered {
                question,
                unanswered,
            };
            let answer = self.ask(ask).await;
            answer.and_then(|answer| answer.way).unwrap_or(Choice::Stop)
        })
    }

    fn step(&self, step: Step) {
        send(&self.events, &Event::Step { step });
    }

    fn notice(&self, text: &str) {
        // This comes from a host that nobody has signed in to yet, so it must
        // not control the terminal.
        let text = text
            .chars()
            .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
            .collect();
        send(&self.events, &Event::Notice { text });
    }
}

impl Screen for Pane {
    fn status(&self, status: Status) {
        let connected = status == Status::Connected;
        if let Status::Failed { .. } = status {
            lock(&self.remember).clear();
        }
        send(&self.events, &Event::Status { status });
        if connected {
            self.keep_secrets();
        }
    }

    fn output(&self, data: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            let size = data.len().min(ON_THE_WAY) as u32;
            if let Ok(room) = self.room.acquire_many(size).await {
                room.forget();
            }
            let _ = self.events.send(InvokeResponseBody::Raw(data));
        })
    }
}

impl Board for Pane {
    fn show(&self, transfer: &Transfer) {
        let transfer = transfer.clone();
        send(&self.events, &Event::Transfer { transfer });
    }

    fn remove(&self, id: u32) {
        send(&self.events, &Event::TransferGone { id });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_late_answer_does_not_accept_the_next_question() {
        let pane = std::sync::Arc::new(Pane::new(Channel::new(|_| Ok(()))));
        let yes = || Some(Answer::default());
        let key = |host: &str| HostKey {
            host: host.into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint: "SHA256:example".into(),
            known: Vec::new(),
        };
        let ask = |host: &str| {
            let (pane, key) = (pane.clone(), key(host));
            tokio::spawn(async move { pane.accept_host_key(key).await })
        };

        let first = ask("one");
        tokio::task::yield_now().await;
        pane.answer(1, yes());
        assert!(first.await.unwrap());

        let second = ask("two");
        tokio::task::yield_now().await;
        // A double click on the first question.
        pane.answer(1, yes());
        assert!(!second.is_finished());
        pane.answer(2, None);
        assert!(!second.await.unwrap());
    }
}
