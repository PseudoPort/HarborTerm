//! The questions that a sign-in can ask.

use zeroize::Zeroizing;

/// Text that is wiped from memory after use.
pub type Secret = Zeroizing<String>;

/// Answers the questions of one sign-in. The calls come from the VPN's own
/// thread, so they may wait for a person.
pub trait Prompt: Send {
    /// The computer does not trust this certificate. Return true to go on.
    fn accept_certificate(&mut self, certificate: &Certificate) -> bool;

    /// Returns one answer per field, in the same order, or `None` to stop. For
    /// a choice, the answer is [`Choice::name`].
    ///
    /// A wrong password brings the same form again, with [`Form::error`] set.
    fn fill_in(&mut self, form: &Form) -> Option<Vec<Secret>>;

    /// OpenConnect leaves out messages with more detail than this.
    fn log_level(&self) -> Level {
        Level::Info
    }

    fn log(&mut self, _level: Level, _message: &str) {}
}

#[derive(Debug, Clone)]
pub struct Certificate {
    pub host: String,
    /// `pin-sha256:...`, the same text that the openconnect tool shows.
    pub fingerprint: String,
    /// What is wrong with it.
    pub problem: String,
}

#[derive(Debug, Clone, Default)]
pub struct Form {
    pub banner: Option<String>,
    pub message: Option<String>,
    pub error: Option<String>,
    pub fields: Vec<Field>,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: String,
    pub label: String,
    pub kind: FieldKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    Password,
    /// The gateway's list of groups comes as a form of its own, first.
    Choice(Vec<Choice>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Info,
    Debug,
    Trace,
}
