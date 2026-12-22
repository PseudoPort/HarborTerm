use std::pin::Pin;

use serde::{Deserialize, Serialize};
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

    /// The host does not answer, and nothing says that it is behind a VPN.
    fn choose_way(&self, _question: Unanswered) -> BoxFuture<'_, Choice> {
        Box::pin(std::future::ready(Choice::Stop))
    }

    /// How far the connection is on its way to the first host.
    fn step(&self, _step: Step) {}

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
pub struct Unanswered {
    pub host: String,
    pub problem: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", content = "vpn", rename_all = "camelCase")]
pub enum Choice {
    Vpn(i64),
    DirectlyAgain,
    Stop,
}

/// The numbers belong to the VPN profiles of the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Step {
    /// The host is behind this VPN. Maybe the computer is there as well.
    TryDirectly {
        vpn: i64,
    },
    /// This VPN has to connect first.
    WaitForVpn {
        vpn: i64,
        tried_directly: bool,
    },
    /// The way is open.
    Direct,
    Through {
        vpn: i64,
    },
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
