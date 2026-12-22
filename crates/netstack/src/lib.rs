//! TCP and DNS over a pair of packet queues, all inside this process.
//!
//! The VPN library gives us raw IP packets. Windows would need a network
//! adapter, and so an administrator, to turn them into connections. This crate
//! does that work itself: [`Stack::connect`] gives a stream that SSH can use
//! like any other.

mod clock;
mod device;
#[cfg(any(test, feature = "test-server"))]
pub mod server;
mod stream;
#[cfg(test)]
mod tests;

use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::Duration;

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::{dns, tcp};
use smoltcp::time::Instant;
use smoltcp::wire::{DnsQueryType, HardwareAddress, IpCidr};
use tokio::sync::{Notify, mpsc, watch};

use clock::Clock;
use device::Device;
pub use stream::TcpStream;

/// Enough for a fast link with a long delay, such as 100 Mbit/s at 20 ms.
const BUFFER_SIZE: usize = 256 * 1024;
/// How many received packets go through the stack in one go.
const BATCH: usize = 64;
/// While the tunnel takes nothing, packets above this number get lost, as on any
/// full network. The other side sends them again.
const QUEUE_LIMIT: usize = 1024;
/// How long a dropped connection may take to say goodbye.
const LINGER: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(10);
/// How long the other side may leave data unanswered while the tunnel works.
const PATIENCE: smoltcp::time::Duration = smoltcp::time::Duration::from_secs(120);
const FIRST_LOCAL_PORT: u16 = 49152;

/// The address and name servers that the VPN gateway gave us.
#[derive(Debug, Clone)]
pub struct Settings {
    /// Our own addresses, at most one IPv4 and one IPv6.
    pub addresses: Vec<IpAddr>,
    pub mtu: usize,
    pub dns_servers: Vec<IpAddr>,
    /// Added to names without a dot, so `db1` becomes `db1.corp.example`.
    pub domain: Option<String>,
}

/// Raw IP packets, one per item. `outbound` goes to the tunnel, `inbound` comes
/// from it. The stack stops when `inbound` closes.
#[derive(Debug)]
pub struct Link {
    pub outbound: mpsc::Sender<Vec<u8>>,
    pub inbound: mpsc::Receiver<Vec<u8>>,
}

/// One VPN connection's network. Clones share the same network.
#[derive(Clone)]
pub struct Stack {
    shared: Arc<Shared>,
}

pub(crate) struct Shared {
    state: Mutex<State>,
    /// Told after every change that may give the stack something to send.
    changed: Notify,
    /// Turns true once, when the tunnel is gone.
    closed: watch::Sender<bool>,
}

pub(crate) struct State {
    clock: Clock,
    interface: Interface,
    device: Device,
    pub(crate) sockets: SocketSet<'static>,
    dns: SocketHandle,
    has_dns: bool,
    domain: Option<String>,
    next_port: u16,
    /// Streams that the caller dropped, with the time they get cut off.
    leaving: Vec<(SocketHandle, Instant)>,
    /// Streams with data that the other side has not taken yet, and since when.
    unanswered: Vec<(SocketHandle, Instant)>,
}

impl Shared {
    /// No code panics while it holds this lock, so a poisoned lock is still fine.
    pub(crate) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn is_closed(&self) -> bool {
        *self.closed.borrow()
    }

    pub(crate) fn changed(&self) {
        self.changed.notify_one();
    }
}

impl Stack {
    /// Starts the network. Needs a tokio runtime.
    pub fn start(settings: Settings, link: Link) -> io::Result<Self> {
        let mut device = Device::new(link.outbound, settings.mtu);
        let mut config = Config::new(HardwareAddress::Ip);
        // The operating system seeds RandomState. Sequence numbers and ports
        // must not be guessable from outside.
        config.random_seed = RandomState::new().hash_one(std::process::id());
        let clock = Clock::new();
        let mut interface = Interface::new(config, &mut device, clock.now());

        let mut too_many = false;
        interface.update_ip_addrs(|list| {
            for address in &settings.addresses {
                let prefix = if address.is_ipv4() { 32 } else { 128 };
                too_many |= list.push(IpCidr::new((*address).into(), prefix)).is_err();
            }
        });
        if too_many {
            return Err(io::Error::other("the gateway gave too many addresses"));
        }
        // On a tunnel the next hop is never used. The routes only say "send".
        let routes = interface.routes_mut();
        let no_room = |_| io::Error::other("no room for the default route");
        routes
            .add_default_ipv4_route(Ipv4Addr::new(0, 0, 0, 1))
            .map_err(no_room)?;
        routes
            .add_default_ipv6_route(Ipv6Addr::LOCALHOST)
            .map_err(no_room)?;

        let servers: Vec<_> = settings
            .dns_servers
            .iter()
            .take(smoltcp::config::DNS_MAX_SERVER_COUNT)
            .map(|server| (*server).into())
            .collect();
        let mut sockets = SocketSet::new(Vec::new());
        let dns = sockets.add(dns::Socket::new(&servers, Vec::new()));

        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                clock,
                interface,
                device,
                sockets,
                dns,
                has_dns: !servers.is_empty(),
                domain: settings.domain,
                next_port: FIRST_LOCAL_PORT,
                leaving: Vec::new(),
                unanswered: Vec::new(),
            }),
            changed: Notify::new(),
            closed: watch::Sender::new(false),
        });
        tokio::spawn(drive(shared.clone(), link.inbound));
        Ok(Self { shared })
    }

    /// Opens a TCP connection to an address behind the VPN.
    ///
    /// It keeps trying until the other side answers, so give it a time limit.
    pub async fn connect(&self, remote: SocketAddr) -> io::Result<TcpStream> {
        let mut stream = {
            let mut state = self.shared.lock();
            if self.shared.is_closed() {
                return Err(io::ErrorKind::NotConnected.into());
            }
            let port = state.free_port();
            let mut socket = tcp::Socket::new(
                tcp::SocketBuffer::new(vec![0; BUFFER_SIZE]),
                tcp::SocketBuffer::new(vec![0; BUFFER_SIZE]),
            );
            // Key presses must leave at once.
            socket.set_nagle_enabled(false);
            socket.set_congestion_control(tcp::CongestionControl::Cubic);
            socket
                .connect(state.interface.context(), remote, port)
                .map_err(|error| io::Error::new(io::ErrorKind::AddrNotAvailable, error))?;
            TcpStream::new(self.shared.clone(), state.sockets.add(socket))
        };
        self.shared.changed();
        stream.connected().await?;
        Ok(stream)
    }

    /// Looks a name up at the VPN's own name servers.
    pub async fn resolve(&self, name: &str) -> io::Result<Vec<IpAddr>> {
        if let Ok(address) = name.parse() {
            return Ok(vec![address]);
        }
        let (name, has_v6) = {
            let state = self.shared.lock();
            if !state.has_dns {
                return Err(io::Error::other("the VPN gave no name server"));
            }
            let name = match &state.domain {
                Some(domain) if !name.contains('.') => format!("{name}.{domain}"),
                _ => name.to_owned(),
            };
            (name, state.interface.ipv6_addr().is_some())
        };
        let v4 = self.query(&name, DnsQueryType::A).await;
        let v6 = if has_v6 {
            self.query(&name, DnsQueryType::Aaaa).await
        } else {
            Ok(Vec::new())
        };
        let mut found = Vec::new();
        found.extend(v4.iter().flatten());
        found.extend(v6.iter().flatten());
        if found.is_empty() {
            v4?;
            v6?;
            return Err(not_found(&name));
        }
        Ok(found)
    }

    async fn query(&self, name: &str, kind: DnsQueryType) -> io::Result<Vec<IpAddr>> {
        let mut query = Query {
            stack: self,
            handle: Some({
                let mut state = self.shared.lock();
                let State {
                    interface,
                    sockets,
                    dns,
                    ..
                } = &mut *state;
                sockets
                    .get_mut::<dns::Socket>(*dns)
                    .start_query(interface.context(), name, kind)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?
            }),
        };
        self.shared.changed();
        let answer = std::future::poll_fn(|cx| {
            let Some(handle) = query.handle else {
                return Poll::Ready(Err(not_found(name)));
            };
            let mut state = self.shared.lock();
            let dns = state.dns;
            let socket = state.sockets.get_mut::<dns::Socket>(dns);
            match socket.get_query_result(handle) {
                Err(dns::GetQueryResultError::Pending) => {
                    socket.register_query_waker(handle, cx.waker());
                    Poll::Pending
                }
                // Both other answers give the slot back.
                Err(dns::GetQueryResultError::Failed) => {
                    query.handle = None;
                    Poll::Ready(Err(not_found(name)))
                }
                Ok(found) => {
                    query.handle = None;
                    Poll::Ready(Ok(found.into_iter().map(IpAddr::from).collect()))
                }
            }
        });
        let mut closed = self.shared.closed.subscribe();
        tokio::select! {
            answer = answer => answer,
            // Nothing wakes a lookup when the tunnel is gone.
            _ = closed.wait_for(|closed| *closed) => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// The tunnel is down for now. Time stands still for every stream, so none
    /// of them gives up.
    pub fn pause(&self) {
        self.shared.lock().clock.pause();
        self.shared.changed();
    }

    /// The tunnel works again. Lost packets go out at once.
    pub fn resume(&self) {
        let mut state = self.shared.lock();
        if let Some(skipped) = state.clock.resume() {
            for (_, since) in &mut state.unanswered {
                *since += skipped;
            }
        }
        drop(state);
        self.shared.changed();
    }

    /// How many streams are open or about to be.
    pub fn open_streams(&self) -> usize {
        let state = self.shared.lock();
        state.send_queues().len() - state.leaving.len()
    }

    /// True after the tunnel is gone. Every stream has ended by then.
    pub fn is_closed(&self) -> bool {
        self.shared.is_closed()
    }
}

fn not_found(name: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::NotFound,
        format!("the VPN's name servers do not know {name}"),
    )
}

/// Gives the slot back when the caller stops waiting.
struct Query<'a> {
    stack: &'a Stack,
    handle: Option<dns::QueryHandle>,
}

impl Drop for Query<'_> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let mut state = self.stack.shared.lock();
            let dns = state.dns;
            state
                .sockets
                .get_mut::<dns::Socket>(dns)
                .cancel_query(handle);
        }
    }
}

impl State {
    fn free_port(&mut self) -> u16 {
        loop {
            let port = self.next_port;
            self.next_port = port.checked_add(1).unwrap_or(FIRST_LOCAL_PORT);
            let used = self.sockets.iter().any(|(_, socket)| match socket {
                smoltcp::socket::Socket::Tcp(tcp) => {
                    tcp.local_endpoint().is_some_and(|local| local.port == port)
                }
                _ => false,
            });
            if !used {
                return port;
            }
        }
    }

    pub(crate) fn tcp(&mut self, handle: SocketHandle) -> &mut tcp::Socket<'static> {
        self.sockets.get_mut(handle)
    }

    /// Lets a dropped stream send what it still has, but not forever.
    pub(crate) fn leave(&mut self, handle: SocketHandle) {
        let socket = self.tcp(handle);
        socket.close();
        // The last answer must be out before the socket goes away.
        socket.set_ack_delay(None);
        self.leaving.push((handle, self.clock.now() + LINGER));
    }

    fn poll(&mut self) -> Option<Duration> {
        let now = self.clock.advance();
        self.device.blocked = false;
        let waiting = self.send_queues();
        self.interface
            .poll(now, &mut self.device, &mut self.sockets);

        let mut next = self.interface.poll_delay(now, &self.sockets);
        if let Some(left) = self.give_up_on_silence(now, &waiting) {
            next = Some(next.map_or(left, |next| next.min(left)));
        }
        let sockets = &mut self.sockets;
        let unanswered = &mut self.unanswered;
        let blocked = self.device.blocked;
        self.leaving.retain(|&(handle, deadline)| {
            let socket = sockets.get_mut::<tcp::Socket>(handle);
            // Waiting out the usual delay after a goodbye has no use here. Every
            // connection gets a new port.
            let done = matches!(socket.state(), tcp::State::Closed | tcp::State::TimeWait);
            if done && !blocked {
                sockets.remove(handle);
                unanswered.retain(|(known, _)| *known != handle);
                return false;
            }
            if now >= deadline {
                // The next round sends the reset and removes it.
                socket.abort();
                next = Some(smoltcp::time::Duration::ZERO);
            } else {
                let left = deadline - now;
                next = Some(next.map_or(left, |next| next.min(left)));
            }
            true
        });
        self.clock.expect(next);
        next.map(Into::into)
    }

    fn send_queues(&self) -> Vec<(SocketHandle, usize)> {
        self.sockets
            .iter()
            .filter_map(|(handle, socket)| match socket {
                smoltcp::socket::Socket::Tcp(tcp) => Some((handle, tcp.send_queue())),
                _ => None,
            })
            .collect()
    }

    /// Ends the streams whose other side takes nothing any more. The time limit
    /// of smoltcp would also end the ones that are only quiet.
    ///
    /// Returns the time until the next one. `before` is what every stream had
    /// to send when this round began.
    fn give_up_on_silence(
        &mut self,
        now: Instant,
        before: &[(SocketHandle, usize)],
    ) -> Option<smoltcp::time::Duration> {
        let mut next = None;
        for &(handle, before) in before {
            let left = self.tcp(handle).send_queue();
            let known = self
                .unanswered
                .iter()
                .position(|(known, _)| *known == handle);
            let since = match known {
                Some(at) if left == 0 => {
                    self.unanswered.swap_remove(at);
                    continue;
                }
                None if left == 0 => continue,
                Some(at) => {
                    if left < before {
                        self.unanswered[at].1 = now;
                    }
                    self.unanswered[at].1
                }
                None => {
                    self.unanswered.push((handle, now));
                    now
                }
            };
            let mut wait = PATIENCE;
            if now >= since + PATIENCE {
                self.tcp(handle).abort();
                self.unanswered.retain(|(known, _)| *known != handle);
                // The next round sends the reset.
                wait = smoltcp::time::Duration::ZERO;
            } else {
                wait -= now - since;
            }
            next = Some(next.map_or(wait, |next: smoltcp::time::Duration| next.min(wait)));
        }
        next
    }

    fn close(&mut self) {
        let handles: Vec<_> = self
            .sockets
            .iter()
            .filter(|(_, socket)| matches!(socket, smoltcp::socket::Socket::Tcp(_)))
            .map(|(handle, _)| handle)
            .collect();
        for handle in handles {
            self.tcp(handle).abort();
        }
        for (handle, _) in std::mem::take(&mut self.leaving) {
            self.sockets.remove(handle);
        }
        self.unanswered.clear();
    }
}

/// Moves packets until the tunnel closes.
async fn drive(shared: Arc<Shared>, mut inbound: mpsc::Receiver<Vec<u8>>) {
    loop {
        let (delay, blocked, outbound) = {
            let mut state = shared.lock();
            let delay = state.poll();
            (delay, state.device.blocked, state.device.outbound())
        };
        let timer = async {
            match delay {
                // A full tunnel ends the wait, not the clock. The clock would
                // say "now" again and again.
                _ if blocked => drop(outbound.reserve().await),
                Some(delay) => tokio::time::sleep(delay).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            packet = inbound.recv() => {
                let Some(packet) = packet else { break };
                let mut state = shared.lock();
                let queue = &mut state.device.inbound;
                if queue.len() >= QUEUE_LIMIT {
                    continue;
                }
                queue.push_back(packet);
                while queue.len() < BATCH {
                    let Ok(packet) = inbound.try_recv() else { break };
                    queue.push_back(packet);
                }
            }
            () = shared.changed.notified() => {}
            () = timer => {}
        }
        if outbound.is_closed() {
            break;
        }
    }
    let mut state = shared.lock();
    shared.closed.send_replace(true);
    state.close();
}
