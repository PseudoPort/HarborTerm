//! The way to the first host of a connection.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use harborterm_core::Way;
use russh::client;
use russh::keys::PublicKeyOrCertificate;
use russh::{Preferred, client::Handler};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::trust::known_first;
use crate::{BoxFuture, Error, KnownHosts, Prompt, Step};

/// How long a host may take to answer.
pub(crate) const PATIENCE: Duration = Duration::from_secs(20);

/// Opens connections, directly or through a VPN.
pub trait Dialer: Send + Sync + 'static {
    fn dial<'a>(&'a self, call: Call<'a>) -> BoxFuture<'a, Result<Line, Error>>;
}

pub struct Call<'a> {
    pub host: &'a str,
    pub port: u16,
    pub way: Way,
    pub cause: Cause,
    /// Answers questions about the way, and shows how far it is.
    pub prompt: &'a Arc<dyn Prompt>,
}

/// Why something connects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The person wants it now.
    Person,
    /// The last connection got lost.
    Retry,
}

pub struct Line {
    pub stream: Box<dyn Stream>,
    /// The line takes care of drops itself. Silence then means nothing.
    pub is_patient: bool,
    /// The last step of the way. Everybody who shares the line hears it.
    pub way: Step,
}

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}

impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// The normal network of the computer, and nothing else.
pub struct Direct;

impl Dialer for Direct {
    fn dial<'a>(&'a self, call: Call<'a>) -> BoxFuture<'a, Result<Line, Error>> {
        Box::pin(dial_directly(call.host, call.port, PATIENCE))
    }
}

pub async fn dial_directly(host: &str, port: u16, patience: Duration) -> Result<Line, Error> {
    let stream = timeout(patience, connect(host, port))
        .await
        .map_err(|_| Error::Timeout(host.to_owned()))??;
    Ok(Line {
        stream: Box::new(stream),
        is_patient: false,
        way: Step::Direct,
    })
}

async fn connect(host: &str, port: u16) -> Result<TcpStream, Error> {
    let addresses: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| Error::UnknownName(host.to_owned()))?
        .collect();
    let stream = TcpStream::connect(addresses.as_slice())
        .await
        .map_err(|error| Error::unreachable(host, port, &error))?;
    // Key presses must leave at once.
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

impl Error {
    pub fn unreachable(host: &str, port: u16, error: &io::Error) -> Self {
        Self::Unreachable {
            host: host.to_owned(),
            reason: match error.kind() {
                io::ErrorKind::ConnectionRefused => format!("nothing answers on port {port}"),
                _ => error.to_string(),
            },
            refused: error.kind() == io::ErrorKind::ConnectionRefused,
        }
    }
}

/// Finds out whether the saved host answers here. Another computer can have the
/// same address in another network, but not the same key. Nothing about the
/// person goes out.
pub async fn is_known_host(
    host: &str,
    port: u16,
    known_hosts: &KnownHosts,
    patience: Duration,
) -> bool {
    let known = known_hosts.keys(host, port).unwrap_or_default();
    if known.is_empty() {
        return false;
    }
    struct Compare {
        known: Vec<russh::keys::PublicKey>,
        is_same: Option<tokio::sync::oneshot::Sender<bool>>,
    }

    impl Handler for Compare {
        type Error = russh::Error;

        async fn check_server_key(
            &mut self,
            key: &PublicKeyOrCertificate,
        ) -> Result<bool, russh::Error> {
            let is_same = match key {
                PublicKeyOrCertificate::PublicKey { key, .. } => {
                    let data = key.key_data();
                    self.known.iter().any(|known| known.key_data() == data)
                }
                PublicKeyOrCertificate::Certificate(_) => false,
            };
            if let Some(sender) = self.is_same.take() {
                let _ = sender.send(is_same);
            }
            // That is all we wanted to know.
            Ok(false)
        }
    }

    let mut preferred = Preferred::default();
    preferred.key = known_first(&preferred.key, &known).into();
    let config = Arc::new(client::Config {
        preferred,
        ..Default::default()
    });
    let (sender, is_same) = tokio::sync::oneshot::channel();
    let compare = Compare {
        known,
        is_same: Some(sender),
    };
    let look = async {
        let stream = connect(host, port).await.ok()?;
        let _ = client::connect_stream(config, stream, compare).await;
        is_same.await.ok()
    };
    timeout(patience, look).await.ok().flatten() == Some(true)
}
