use std::sync::Arc;

use harborterm_netstack::{Settings, Stack};
use tokio::sync::oneshot;

use crate::ffi::{Library, Session, Stopper};
use crate::{EndReason, Error, Network, Prompt, tunnel};

/// A working VPN connection. Dropping it disconnects.
pub struct Connection {
    network: Network,
    stack: Stack,
    stop: StopOnDrop,
    end: oneshot::Receiver<Result<EndReason, Error>>,
    ended: Option<EndReason>,
}

struct StopOnDrop(Arc<Stopper>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Signs in and opens the tunnel. `gateway` is a name or an `https://` address.
///
/// Dropping the future stops the sign-in.
pub async fn connect(
    library: Arc<Library>,
    gateway: &str,
    prompt: Box<dyn Prompt>,
) -> Result<Connection, Error> {
    let (ours, theirs) = tunnel::pipe().await?;
    let stop = StopOnDrop(Arc::default());
    let (ready, wait_ready) = oneshot::channel();
    let (send_end, end) = oneshot::channel();

    // OpenConnect waits inside its own calls, so it gets a thread of its own.
    let gateway = gateway.to_owned();
    let stopper = stop.0.clone();
    std::thread::Builder::new()
        .name("openconnect".into())
        .spawn(move || {
            let result =
                Session::new(library, prompt, theirs, ready, stopper).and_then(|session| {
                    session.sign_in(&gateway)?;
                    session.open_tunnel()?;
                    Ok(session.run())
                });
            // The app may have stopped listening.
            let _ = send_end.send(result);
        })?;

    let Ok(network) = wait_ready.await else {
        return Err(match end.await {
            Ok(Err(error)) => error,
            Ok(Ok(EndReason::Disconnected)) => Error::Cancelled,
            _ => Error::Tunnel("it closed before it was ready".into()),
        });
    };
    let stack = Stack::start(
        Settings {
            addresses: network.addresses.clone(),
            mtu: network.mtu,
            dns_servers: network.dns_servers.clone(),
            domain: network.domain.clone(),
        },
        tunnel::carry(ours),
    )?;
    Ok(Connection {
        network,
        stack,
        stop,
        end,
        ended: None,
    })
}

impl Connection {
    pub fn network(&self) -> &Network {
        &self.network
    }

    /// Opens connections to hosts behind the VPN.
    pub fn stack(&self) -> &Stack {
        &self.stack
    }

    /// Waits until the session ends by itself.
    pub async fn ended(&mut self) -> EndReason {
        if let Some(reason) = self.ended {
            return reason;
        }
        let reason = match (&mut self.end).await {
            Ok(Ok(reason)) => reason,
            _ => EndReason::Lost,
        };
        self.ended = Some(reason);
        reason
    }

    /// Signs off at the gateway and waits until that is done.
    pub async fn disconnect(mut self) -> EndReason {
        self.stop.0.stop();
        self.ended().await
    }
}
