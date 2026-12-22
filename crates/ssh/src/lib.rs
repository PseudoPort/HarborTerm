//! SSH shells and file transfers that come back after a lost connection.
//!
//! A [`Link`] is one signed-in connection to a host, through its jump hosts.
//! Every [`Shell`] on it has a screen of its own, but shares the sign-in, and
//! so do its [`Files`]. A [`Queue`] copies files one after the other.

mod dial;
mod error;
mod files;
mod link;
pub mod local;
mod prompt;
mod shell;
mod sign_in;
mod transfer;
mod trust;

pub use dial::{Call, Cause, Dialer, Direct, Line, Stream, dial_directly, is_known_host};
pub use error::Error;
pub use files::{Entry, Files, Folder, Kind};
pub use link::{Connection, Link, Target};
pub use prompt::{
    BoxFuture, Choice, Field, Form, HostKey, Prompt, Secret, SecretId, Step, Unanswered,
};
pub use shell::{Input, Screen, Shell, Size, Status};
pub use transfer::{Board, Check, Conflict, Direction, Order, Queue, State, Transfer};
pub use trust::KnownHosts;
