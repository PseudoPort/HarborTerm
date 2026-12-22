//! The part of HarborTerm that knows nothing about windows or sockets.

pub mod address;
mod protocol;
pub mod route;

pub use address::{AddressError, HostAddress};
pub use protocol::Protocol;
pub use route::{Route, RouteReason, VpnScope, Vpns, Way, pick_route};
