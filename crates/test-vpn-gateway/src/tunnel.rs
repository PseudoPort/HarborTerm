//! The tunnel and the network behind it. A session outlives its connection, so
//! a client can come back with the same cookie and find everything as it was.

use std::collections::HashMap;
use std::io;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use harborterm_netstack::server::answer_name;
use harborterm_netstack::{Link, Settings, Stack};
use tokio::io::{AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;
use tokio_rustls::server::TlsStream;

use crate::{HOST, HOST_NAMES, NAME_SERVER, Rules, Shared, lock};

const MTU: usize = 1300;
const QUEUE: usize = 256;
/// How many connections to one port can arrive at the same moment.
const BACKLOG: usize = 4;

// The kinds of message in the tunnel
const DATA: u8 = 0;
const SIGN_OF_LIFE: u8 = 3;
const STILL_HERE: u8 = 4;
const GOODBYE: u8 = 5;
const KEEP_ALIVE: u8 = 7;
const HEADER: usize = 8;

#[derive(Default)]
pub(crate) struct Sessions {
    last: u8,
    open: HashMap<String, Session>,
}

struct Session {
    address: Ipv4Addr,
    ends: Option<Instant>,
    to_host: mpsc::Sender<Vec<u8>>,
    /// The connection that carries the session now.
    client: watch::Sender<Option<mpsc::Sender<Vec<u8>>>>,
    tasks: Vec<AbortHandle>,
}

impl Drop for Session {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Sessions {
    pub(crate) fn count(&self) -> usize {
        self.open.len()
    }

    pub(crate) fn clear(&mut self) {
        self.open.clear();
    }

    /// Every session gets another address, like at a real gateway.
    pub(crate) fn add(&mut self, cookie: String, rules: &Rules) -> io::Result<()> {
        self.last = self.last % 200 + 1;
        let address = Ipv4Addr::new(198, 18, 88, self.last);
        let session = Session::start(address, rules)?;
        self.open.insert(cookie, session);
        Ok(())
    }

    fn find(&mut self, cookie: &str) -> Option<&Session> {
        let is_over = |session: &Session| session.ends.is_some_and(|ends| ends <= Instant::now());
        self.open.retain(|_, session| !is_over(session));
        self.open.get(cookie)
    }
}

impl Session {
    fn start(address: Ipv4Addr, rules: &Rules) -> io::Result<Self> {
        let (outbound, mut from_host) = mpsc::channel::<Vec<u8>>(QUEUE);
        let (to_host, inbound) = mpsc::channel(QUEUE);
        let settings = Settings {
            addresses: vec![HOST.into()],
            mtu: MTU,
            dns_servers: Vec::new(),
            domain: None,
        };
        let stack = Stack::start(settings, Link { outbound, inbound })?;

        let client = watch::Sender::new(None::<mpsc::Sender<Vec<u8>>>);
        let current = client.subscribe();
        let carry = tokio::spawn(async move {
            while let Some(packet) = from_host.recv().await {
                // Without a client, packets get lost like on any network.
                let client = current.borrow().clone();
                if let Some(client) = client {
                    let _ = client.send(message(DATA, &packet)).await;
                }
            }
        });
        let mut tasks = vec![carry.abort_handle()];
        for (&port, &real_port) in &rules.ports {
            for _ in 0..BACKLOG {
                let answer = tokio::spawn(answer_port(stack.clone(), port, real_port));
                tasks.push(answer.abort_handle());
            }
        }
        Ok(Self {
            address,
            ends: rules.time_limit.map(|limit| Instant::now() + limit),
            to_host,
            client,
            tasks,
        })
    }
}

/// The host behind the gateway passes its connections on to this computer.
async fn answer_port(stack: Stack, port: u16, real_port: u16) {
    while !stack.is_closed() {
        let mut near = stack.listen(port);
        if near.connected().await.is_err() {
            continue;
        }
        tokio::spawn(async move {
            if let Ok(mut far) = TcpStream::connect((Ipv4Addr::LOCALHOST, real_port)).await {
                let _ = far.set_nodelay(true);
                let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
            }
        });
    }
}

fn message(kind: u8, content: &[u8]) -> Vec<u8> {
    let mut message = b"STF\x01".to_vec();
    message.extend((content.len() as u16).to_be_bytes());
    message.extend([kind, 0]);
    message.extend(content);
    message
}

pub(crate) async fn run(
    shared: &Arc<Shared>,
    mut stream: BufReader<TlsStream<TcpStream>>,
    cookie: &str,
) -> io::Result<()> {
    let (to_client, mut for_client) = mpsc::channel(QUEUE);
    let session = lock(&shared.sessions).find(cookie).map(|session| {
        session.client.send_replace(Some(to_client.clone()));
        let left = session.ends.map(|ends| ends - Instant::now());
        (
            session.address,
            left,
            session.to_host.clone(),
            session.client.subscribe(),
        )
    });
    let Some((address, left, to_host, mut current)) = session else {
        stream
            .write_all(b"HTTP/1.1 401 Unauthorized\r\n\r\n")
            .await?;
        return stream.flush().await;
    };
    current.mark_unchanged();
    shared.tunnels.fetch_add(1, Ordering::SeqCst);

    let mut answer = format!(
        "HTTP/1.1 200 CONNECTED\r\n\
         X-CSTP-Version: 1\r\n\
         X-CSTP-Address: {address}\r\n\
         X-CSTP-Netmask: 255.255.255.255\r\n\
         X-CSTP-DNS: {NAME_SERVER}\r\n\
         X-CSTP-MTU: {MTU}\r\n\
         X-CSTP-DPD: 30\r\n\
         X-CSTP-Keepalive: 60\r\n"
    );
    if !shared.rules.silent {
        answer += "X-CSTP-Split-Include: 198.18.77.0/255.255.255.0\r\n\
                   X-CSTP-Split-Exclude: 198.18.77.200/255.255.255.255\r\n\
                   X-CSTP-Default-Domain: corp.test\r\n\
                   X-CSTP-Split-DNS: corp.test\r\n\
                   X-CSTP-Split-DNS: db.test\r\n";
    }
    if let Some(left) = left {
        answer += &format!("X-CSTP-Session-Timeout: {}\r\n", left.as_secs().max(1));
    }
    stream.write_all(format!("{answer}\r\n").as_bytes()).await?;
    stream.flush().await?;

    let (mut read, mut write) = tokio::io::split(stream);
    let receive = async {
        let mut header = [0; HEADER];
        loop {
            read.read_exact(&mut header).await?;
            let mut content = vec![0; u16::from_be_bytes([header[4], header[5]]).into()];
            read.read_exact(&mut content).await?;
            match header[6] {
                DATA => {
                    let find = |name: &str| HOST_NAMES.contains(&name).then_some(HOST);
                    let answer = match answer_name(&content, find) {
                        Some(answer) => to_client.send(message(DATA, &answer)).await.is_ok(),
                        None => to_host.send(content).await.is_ok(),
                    };
                    if !answer {
                        return Ok(());
                    }
                }
                SIGN_OF_LIFE => {
                    let _ = to_client.send(message(STILL_HERE, &content)).await;
                }
                GOODBYE => {
                    lock(&shared.sessions).open.remove(cookie);
                    return Ok(());
                }
                STILL_HERE | KEEP_ALIVE => {}
                kind => return Err(io::Error::other(format!("message of kind {kind}"))),
            }
        }
    };
    let send = async {
        while let Some(message) = for_client.recv().await {
            write.write_all(&message).await?;
            if for_client.is_empty() {
                write.flush().await?;
            }
        }
        Ok(())
    };
    let over = async {
        // A newer connection takes over, or the session ends.
        let _ = current.changed().await;
        Ok(())
    };
    let limit = async {
        match left {
            Some(left) => tokio::time::sleep(left).await,
            None => std::future::pending().await,
        }
        Ok(())
    };
    let result = tokio::select! {
        result = receive => result,
        result = send => result,
        result = over => result,
        result = limit => result,
    };
    let _ = write.shutdown().await;
    result
}
