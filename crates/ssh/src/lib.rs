//! SSH shells that come back after a lost connection.
//!
//! A [`Link`] is one signed-in connection to a host, through its jump hosts.
//! Every [`Shell`] on it has a screen of its own, but shares the sign-in.

mod error;
mod link;
mod prompt;
mod shell;
mod sign_in;
mod trust;

pub use error::Error;
pub use link::{Connection, Link, Target};
pub use prompt::{BoxFuture, Field, Form, HostKey, Prompt, Secret, SecretId};
pub use shell::{Input, Screen, Shell, Size, Status};
pub use trust::KnownHosts;
