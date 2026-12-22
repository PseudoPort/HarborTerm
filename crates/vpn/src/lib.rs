//! Signs in to a VPN gateway and gives the app the network behind it.
//!
//! OpenConnect does the VPN protocol. It is a separate library that is only
//! loaded when somebody connects, so the app works the same without it. The
//! packets go through a private pipe to `harborterm-netstack`, not through a
//! network adapter, so none of this needs administrator rights.

mod connection;
mod ffi;
mod network;
mod prompt;
mod supervisor;
mod surroundings;
mod system;
mod tunnel;

use std::ffi::CStr;

use serde::{Deserialize, Serialize};

pub use connection::{Connection, connect};
pub use ffi::Library;
pub use harborterm_netstack::Stack;
pub use network::Network;
pub use prompt::{Certificate, Choice, Field, FieldKind, Form, Level, Prompt, Secret};
pub use supervisor::{Cause, Entry, Event, Options, Report, SessionReport, State, Vpn};
pub use surroundings::Surroundings;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gateway {
    /// A name or an `https://` address.
    pub address: String,
    pub protocol: Protocol,
}

/// The kinds of gateway that OpenConnect can talk to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Protocol {
    #[default]
    AnyConnect,
    GlobalProtect,
    Fortinet,
    Pulse,
    Juniper,
    F5,
    Array,
}

impl Protocol {
    fn name(self) -> &'static CStr {
        match self {
            Self::AnyConnect => c"anyconnect",
            Self::GlobalProtect => c"gp",
            Self::Fortinet => c"fortinet",
            Self::Pulse => c"pulse",
            Self::Juniper => c"nc",
            Self::F5 => c"f5",
            Self::Array => c"array",
        }
    }
}

/// The connection to the gateway, once the tunnel is up. The session goes on
/// while it is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Up,
    Down,
}

/// Why a connection could not start.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("the OpenConnect library is not installed")]
    NoLibrary,
    #[error("the VPN library could not be loaded: {0}")]
    Library(String),
    #[error("this gateway address does not work: {0}")]
    Gateway(String),
    #[error("the sign-in was cancelled")]
    Cancelled,
    #[error("the sign-in failed: {0}")]
    SignIn(String),
    #[error("the gateway did not open the tunnel: {0}")]
    Tunnel(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Why a connection that worked has ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    /// We asked for it.
    Disconnected,
    /// The session is too old. The person has to sign in again.
    SessionExpired,
    /// The gateway ended the session.
    ClosedByGateway,
    /// The network was gone for too long, or something else went wrong.
    Lost,
}
