//! The questions that a sign-in can ask.

use std::time::Duration;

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

    /// The person signs in on this web page, in their own browser. The browser
    /// then tells the library, so there is nothing to wait for.
    ///
    /// The error says why the page cannot open, and ends the sign-in.
    fn open_browser(&mut self, address: &str) -> Result<(), String>;

    /// The person signs in on this web page, in a window of the app.
    fn open_window(&mut self, address: &str) -> Result<Box<dyn SignInWindow>, String>;

    /// OpenConnect leaves out messages with more detail than this.
    fn log_level(&self) -> Level {
        Level::Info
    }

    fn log(&mut self, _level: Level, _message: &str) {}
}

/// A window with the web page of a sign-in. Dropping it closes the window.
pub trait SignInWindow {
    /// Waits for the next page that has loaded, but not longer than this.
    fn next_page(&mut self, patience: Duration) -> Result<Option<WebPage>, WindowClosed>;
}

/// The person has closed the window.
#[derive(Debug)]
pub struct WindowClosed;

/// What a gateway leaves behind on its pages when the sign-in is over. The
/// pairs are names and values.
#[derive(Default)]
pub struct WebPage {
    pub address: String,
    pub cookies: Vec<(String, Secret)>,
    pub headers: Vec<(String, Secret)>,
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
    /// What the gateway did until it refused the answer before, for the person
    /// to show to somebody. Empty without an error.
    pub steps: Vec<String>,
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
    /// The one that the gateway takes when the person does not pick another.
    pub is_usual: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Info,
    Debug,
    Trace,
}
