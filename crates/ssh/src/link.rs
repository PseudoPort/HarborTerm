use std::iter::once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use harborterm_core::HostAddress;
use harborterm_core::address::Hop;
use russh::client::{self, Handle, Msg};
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use russh::{Channel, Preferred, SshId};
use tokio::net::TcpStream;
use tokio::sync::{Mutex, Notify};

use crate::sign_in::{Answers, sign_in};
use crate::trust::known_first;
use crate::{Error, HostKey, KnownHosts, Prompt};

/// How long a host may take to answer. The time that the person needs for an
/// answer does not count.
const PATIENCE: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub address: HostAddress,
    /// Runs in place of the normal shell, such as `tmux new -A -s main`.
    pub command: Option<String>,
    /// Zero sends no signs of life.
    pub keep_alive: Duration,
}

/// One host that shells can share. It signs in when the first one needs it, and
/// again after the connection got lost or its last shell has ended.
pub struct Link {
    target: Target,
    known_hosts: Arc<KnownHosts>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The shells hold it. An old sign-in without a shell would only wait for
    /// a gateway to get tired of it.
    connection: Weak<Connection>,
    answers: Answers,
}

impl Link {
    pub fn new(target: Target, known_hosts: Arc<KnownHosts>) -> Self {
        Self {
            target,
            known_hosts,
            state: Mutex::default(),
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    /// The same host and sign-in, but with a connection of its own. Some
    /// gateways allow only one terminal per connection.
    pub(crate) async fn separate(&self) -> Self {
        let answers = self.state.lock().await.answers.clone();
        Self {
            target: self.target.clone(),
            known_hosts: self.known_hosts.clone(),
            state: Mutex::new(State {
                connection: Weak::new(),
                answers,
            }),
        }
    }

    /// The working connection, or a new one. Only one caller signs in; the
    /// others wait for the result. It closes when nobody holds it any more.
    pub async fn connection(&self, prompt: Arc<dyn Prompt>) -> Result<Arc<Connection>, Error> {
        let mut state = self.state.lock().await;
        if let Some(connection) = state.connection.upgrade()
            && !connection.is_closed()
        {
            return Ok(connection);
        }
        let connection = Arc::new(self.connect(prompt, &mut state.answers).await?);
        state.connection = Arc::downgrade(&connection);
        Ok(connection)
    }

    async fn connect(
        &self,
        prompt: Arc<dyn Prompt>,
        answers: &mut Answers,
    ) -> Result<Connection, Error> {
        let address = &self.target.address;
        let last = Hop {
            user: address.user.clone(),
            host: address.host.clone(),
            port: address.port,
        };
        let mut hops: Vec<Handle<Client>> = Vec::new();
        for hop in address.jump_hosts.iter().chain(once(&last)) {
            let known = self.known_hosts.keys(&hop.host, hop.port)?;
            let mut preferred = Preferred::default();
            preferred.key = known_first(&preferred.key, &known).into();
            let config = Arc::new(client::Config {
                client_id: SshId::Standard(
                    concat!("SSH-2.0-HarborTerm_", env!("CARGO_PKG_VERSION")).into(),
                ),
                preferred,
                keepalive_interval: Some(self.target.keep_alive).filter(|time| !time.is_zero()),
                nodelay: true,
                ..Default::default()
            });
            let answered = Arc::new(Notify::new());
            let client = Client {
                hop: hop.clone(),
                known_hosts: self.known_hosts.clone(),
                prompt: prompt.clone(),
                answered: answered.clone(),
            };

            let name = &hop.host;
            let connecting = async {
                match hops.last() {
                    None => {
                        let stream = dial(name, hop.port).await?;
                        client::connect_stream(config, stream, client).await
                    }
                    Some(previous) => {
                        let channel = previous
                            .channel_open_direct_tcpip(name, hop.port.into(), "127.0.0.1", 0)
                            .await
                            .map_err(|error| Error::Unreachable {
                                host: name.clone(),
                                reason: format!("the jump host could not connect to it ({error})"),
                            })?;
                        client::connect_stream(config, channel.into_stream(), client).await
                    }
                }
            };
            let too_slow = async {
                if tokio::time::timeout(PATIENCE, answered.notified())
                    .await
                    .is_ok()
                {
                    std::future::pending::<()>().await;
                }
            };
            let mut session = tokio::select! {
                session = connecting => session?,
                () = too_slow => return Err(Error::Timeout(name.clone())),
            };
            let is_last = std::ptr::eq(hop, &last);
            let key_file = address.identity_file.as_deref();
            sign_in(&mut session, hop, key_file, is_last, &prompt, answers).await?;
            hops.push(session);
        }
        Ok(Connection {
            hops,
            had_a_shell: AtomicBool::new(false),
        })
    }
}

async fn dial(host: &str, port: u16) -> Result<TcpStream, Error> {
    let addresses: Vec<_> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| Error::UnknownName(host.to_owned()))?
        .collect();
    let stream = TcpStream::connect(addresses.as_slice())
        .await
        .map_err(|error| Error::Unreachable {
            host: host.to_owned(),
            reason: match error.kind() {
                std::io::ErrorKind::ConnectionRefused => {
                    format!("nothing answers on port {port}")
                }
                _ => error.to_string(),
            },
        })?;
    // Key presses must leave at once.
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// A signed-in host, with the jump hosts on the way to it.
pub struct Connection {
    /// The last one is the host itself. Dropping one ends the ones after it.
    hops: Vec<Handle<Client>>,
    had_a_shell: AtomicBool,
}

impl Connection {
    pub fn is_closed(&self) -> bool {
        self.hops.iter().any(Handle::is_closed)
    }

    pub async fn open_session(&self) -> Result<Channel<Msg>, russh::Error> {
        match self.hops.last() {
            Some(host) => host.channel_open_session().await,
            None => Err(russh::Error::Disconnect),
        }
    }

    /// True for the first shell or file browser that asks.
    pub(crate) fn is_first_shell(&self) -> bool {
        !self.had_a_shell.swap(true, Ordering::Relaxed)
    }
}

pub(crate) struct Client {
    hop: Hop,
    known_hosts: Arc<KnownHosts>,
    prompt: Arc<dyn Prompt>,
    answered: Arc<Notify>,
}

impl client::Handler for Client {
    type Error = Error;

    async fn auth_banner(&mut self, text: &str, _: &mut client::Session) -> Result<(), Error> {
        self.prompt.notice(text);
        Ok(())
    }

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Error> {
        self.answered.notify_one();
        let Hop { host, port, .. } = &self.hop;
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            // We never offer to take a certificate, so this is a broken host.
            return Err(Error::HostKey(host.clone()));
        };
        let known = self.known_hosts.keys(host, *port)?;
        // The comment behind a key in the list does not count.
        if known.iter().any(|known| known.key_data() == key.key_data()) {
            return Ok(true);
        }
        let fingerprint =
            |key: &russh::keys::PublicKey| key.fingerprint(HashAlg::Sha256).to_string();
        let question = HostKey {
            host: host.clone(),
            port: *port,
            algorithm: key.algorithm().to_string(),
            fingerprint: fingerprint(key),
            known: known.iter().map(fingerprint).collect(),
        };
        if !self.prompt.accept_host_key(question).await {
            return Err(Error::HostKey(host.clone()));
        }
        self.known_hosts.save(host, *port, key)?;
        Ok(true)
    }
}
