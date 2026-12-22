//! Lets other programs on this computer use a VPN while it is on.

use std::io;
use std::sync::{Arc, Weak};

use harborterm_core::{Route, pick_route};
use harborterm_proxy::{Connect, Port, Purpose};
use harborterm_ssh::{Error, Stream, dial_directly};
use harborterm_store::VpnProfile;
use serde::Serialize;
use tokio::time::timeout;

use crate::dialer::{PATIENCE, connect_inside};
use crate::vpns::{Live, Vpns};

/// The open ports of one VPN. Dropping it closes them.
#[derive(Default)]
pub struct Sharing {
    wanted: Vec<(u16, Purpose)>,
    ports: Vec<Port>,
}

/// How one port is doing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PortReport {
    pub port: u16,
    /// Why it is closed although it should be open.
    pub problem: Option<String>,
}

impl Sharing {
    /// Opens what the person wants. Without a profile, nothing stays open.
    /// Returns nothing when all is as before.
    pub async fn set(
        &mut self,
        profile: Option<&VpnProfile>,
        way: &Arc<Way>,
    ) -> Option<Vec<PortReport>> {
        let wanted = profile.map(purposes).unwrap_or_default();
        if wanted == self.wanted {
            return None;
        }
        self.wanted = wanted;
        for port in self.ports.drain(..) {
            port.close().await;
        }
        let mut reports = Vec::new();
        for (port, purpose) in &self.wanted {
            let opened = Port::open(*port, purpose.clone(), way.clone()).await;
            let problem = match opened {
                Ok(open) => {
                    self.ports.push(open);
                    None
                }
                Err(error) => Some(explain(&error)),
            };
            reports.push(PortReport {
                port: *port,
                problem,
            });
        }
        Some(reports)
    }
}

fn purposes(profile: &VpnProfile) -> Vec<(u16, Purpose)> {
    let socks = profile
        .socks
        .then_some((profile.socks_port, Purpose::Socks5));
    let forwards = profile.forwards.iter().map(|forward| {
        let purpose = Purpose::Forward {
            host: forward.host.clone(),
            port: forward.host_port,
        };
        (forward.port, purpose)
    });
    socks.into_iter().chain(forwards).collect()
}

fn explain(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::AddrInUse => "another program uses this port".into(),
        io::ErrorKind::PermissionDenied => "the system does not allow this port".into(),
        _ => error.to_string(),
    }
}

/// Where the ports of one VPN lead to.
pub struct Way {
    pub vpns: Weak<Vpns>,
    pub live: Weak<Live>,
}

impl Connect for Way {
    type Stream = Box<dyn Stream>;

    async fn connect(&self, host: &str, port: u16) -> io::Result<Self::Stream> {
        let (vpns, live) = (self.vpns.upgrade(), self.live.upgrade());
        let (Some(vpns), Some(live)) = (vpns, live) else {
            return Err(io::ErrorKind::NetworkUnreachable.into());
        };
        let stack = live.stack().ok_or(io::ErrorKind::NetworkUnreachable)?;
        // A browser with this proxy also opens sites that the VPN does not
        // lead to. A gateway that takes everything gets those as well.
        let is_inside = live.takes_everything() || {
            let id = live.id();
            let profile = vpns.store.vpn(id).map_err(io::Error::other)?;
            let is_forward = profile
                .forwards
                .iter()
                .any(|forward| forward.host == host && forward.host_port == port);
            is_forward || pick_route(host, &[(id, profile.scope())]) != Route::Direct
        };
        if !is_inside {
            let line = dial_directly(host, port, PATIENCE).await;
            return line.map(|line| line.stream).map_err(to_io);
        }
        let connecting = connect_inside(&stack, host, port);
        let stream = timeout(PATIENCE, connecting).await?.map_err(to_io)?;
        Ok(Box::new(stream))
    }
}

/// The program only hears what kind of problem it is.
fn to_io(error: Error) -> io::Error {
    let kind = match &error {
        Error::Unreachable { refused: true, .. } => io::ErrorKind::ConnectionRefused,
        Error::Unreachable { .. } | Error::UnknownName(_) => io::ErrorKind::HostUnreachable,
        Error::Timeout(_) => io::ErrorKind::TimedOut,
        _ => io::ErrorKind::Other,
    };
    io::Error::new(kind, error)
}
