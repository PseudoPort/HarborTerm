use std::pin::Pin;

use serde::Serialize;
use zeroize::Zeroizing;

/// Text that is wiped from memory after use.
pub type Secret = Zeroizing<String>;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a connection has to ask the person.
pub trait Prompt: Send + Sync + 'static {
    /// Asks about a host key that is new or has changed. No password goes to
    /// the host before the answer is true.
    fn accept_host_key(&self, key: HostKey) -> BoxFuture<'_, bool>;

    /// Returns one answer per field, or `None` to stop.
    fn fill_in(&self, form: Form) -> BoxFuture<'_, Option<Vec<Secret>>>;

    /// A text that the host shows before the sign-in.
    fn notice(&self, _text: &str) {}
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKey {
    pub host: String,
    pub port: u16,
    pub algorithm: String,
    pub fingerprint: String,
    /// The keys this host had before. Not empty means that the key has changed,
    /// which can be an attack.
    pub known: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Form {
    pub host: String,
    pub user: Option<String>,
    /// The host's own words.
    pub message: Option<String>,
    /// Why the last answer did not work.
    pub problem: Option<String>,
    pub fields: Vec<Field>,
    /// Set when the answer stays the same next time, so it can be remembered.
    pub secret: Option<SecretId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Field {
    pub label: String,
    pub hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SecretId {
    Password {
        user: String,
        host: String,
        port: u16,
    },
    Passphrase {
        file: String,
    },
}
