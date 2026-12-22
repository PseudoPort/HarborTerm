//! Saved hosts, and passwords in the keychain of the system.

mod hosts;
pub mod keychain;

pub use hosts::{Error, Host, Hosts};
