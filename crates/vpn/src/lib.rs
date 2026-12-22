//! Signs in to a VPN gateway and gives the app the network behind it.
//!
//! OpenConnect does the VPN protocol. It is a separate DLL that is only loaded
//! when somebody connects, so the app works the same without it. The packets go
//! through a private pipe to `harborterm-netstack`, not through a network
//! adapter, so none of this needs administrator rights.
//!
//! Only Windows is written so far.

mod network;
mod prompt;

pub use network::Network;
pub use prompt::{Certificate, Choice, Field, FieldKind, Form, Level, Prompt, Secret};

#[cfg(windows)]
mod connection;
#[cfg(windows)]
mod ffi;
#[cfg(windows)]
mod tunnel;

#[cfg(windows)]
pub use connection::{Connection, connect};
#[cfg(windows)]
pub use ffi::Library;

/// Why a connection could not start.
#[derive(Debug, thiserror::Error)]
pub enum Error {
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
