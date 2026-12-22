use std::sync::Arc;
use std::time::SystemTime;

use harborterm_netstack::{Settings, Stack};
use tokio::sync::{oneshot, watch};

use crate::ffi::{Library, Listeners, Ready, Remote, Session};
use crate::{EndReason, Error, Gateway, Line, Network, Prompt, system, tunnel};

/// A working VPN connection. Dropping it disconnects.
pub struct Connection {
    network: Network,
    until: Option<SystemTime>,
    stack: Stack,
    line: watch::Receiver<Line>,
    remote: StopOnDrop,
    end: oneshot::Receiver<Result<EndReason, Error>>,
    ended: Option<EndReason>,
}

struct StopOnDrop(Arc<Remote>);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.stop();
    }
}

/// Signs in and opens the tunnel. Dropping the future stops the sign-in.
pub async fn connect(
    library: Arc<Library>,
    gateway: &Gateway,
    prompt: Box<dyn Prompt>,
) -> Result<Connection, Error> {
    let (ours, theirs) = system::pipe().await?;
    let remote = StopOnDrop(Arc::default());
    let (ready, wait_ready) = oneshot::channel();
    let (send_line, line) = watch::channel(Line::Up);
    let listeners = Listeners {
        ready,
        line: send_line,
    };
    let (send_end, end) = oneshot::channel();

    // OpenConnect waits inside its own calls, so it gets a thread of its own.
    let gateway = gateway.clone();
    let session_remote = remote.0.clone();
    std::thread::Builder::new()
        .name("openconnect".into())
        .spawn(move || {
            let result = Session::new(library, prompt, theirs, listeners, session_remote).and_then(
                |session| {
                    session.sign_in(&gateway)?;
                    session.open_tunnel()?;
                    Ok(session.run())
                },
            );
            // The app may have stopped listening.
            let _ = send_end.send(result);
        })?;

    let Ok(Ready { network, until }) = wait_ready.await else {
        return Err(match end.await {
            Ok(Err(error)) => error,
            Ok(Ok(EndReason::Disconnected)) => Error::Cancelled,
            _ => Error::Tunnel("it closed before it was ready".into()),
        });
    };
    // The session has the other end of this channel.
    let mut session = line.clone();
    let ended = async move { while session.changed().await.is_ok() {} };
    let stack = Stack::start(
        Settings {
            addresses: network.addresses.clone(),
            mtu: network.mtu,
            dns_servers: network.dns_servers.clone(),
            domain: network.domain.clone(),
        },
        tunnel::carry(ours, ended),
    )?;
    tokio::spawn(follow(line.clone(), stack.clone()));
    Ok(Connection {
        network,
        until,
        stack,
        line,
        remote,
        end,
        ended: None,
    })
}

/// Streams wait while the tunnel is down.
async fn follow(mut line: watch::Receiver<Line>, stack: Stack) {
    while line.changed().await.is_ok() {
        match *line.borrow_and_update() {
            Line::Up => stack.resume(),
            Line::Down | Line::Suspicious => stack.pause(),
        }
    }
}

impl Connection {
    pub fn network(&self) -> &Network {
        &self.network
    }

    /// Opens connections to hosts behind the VPN.
    pub fn stack(&self) -> &Stack {
        &self.stack
    }

    /// When the gateway ends the session, if it has said so.
    pub fn until(&self) -> Option<SystemTime> {
        self.until
    }

    /// Says when the tunnel goes down and comes back.
    pub fn line(&self) -> watch::Receiver<Line> {
        self.line.clone()
    }

    /// Makes a new connection for the same session, without the wait that the
    /// library has between two tries. Streams stay open.
    pub fn reconnect(&self) {
        self.remote.0.reconnect();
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
        self.remote.0.stop();
        self.ended().await
    }
}
