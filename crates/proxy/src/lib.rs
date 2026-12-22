//! Lets other programs on this computer use a connection of the app, through a
//! SOCKS5 proxy or a port that leads to one host.
//!
//! Everything listens on 127.0.0.1 only, so no other computer can use it.

mod socks;

use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncWrite, copy_bidirectional};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

/// Connects to a host, by name or address.
pub trait Connect: Send + Sync + 'static {
    type Stream: AsyncRead + AsyncWrite + Send + Unpin;

    fn connect(
        &self,
        host: &str,
        port: u16,
    ) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

/// What a port on this computer does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Purpose {
    /// The program says where it wants to go.
    Socks5,
    /// Every connection goes to this host.
    Forward { host: String, port: u16 },
}

/// An open port. Dropping it closes the port and every connection through it.
pub struct Port {
    address: SocketAddr,
    task: JoinHandle<()>,
}

impl Port {
    /// Port 0 picks a free one. Needs a tokio runtime.
    pub async fn open(port: u16, purpose: Purpose, connect: Arc<impl Connect>) -> io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let address = listener.local_addr()?;
        let purpose = Arc::new(purpose);
        let task = tokio::spawn(async move {
            let mut programs = JoinSet::new();
            loop {
                let program = tokio::select! {
                    program = listener.accept() => program,
                    // Forgets the ones that are done.
                    Some(_) = programs.join_next() => continue,
                };
                match program {
                    Ok((program, _)) => {
                        let (purpose, connect) = (purpose.clone(), connect.clone());
                        programs.spawn(async move { serve(program, &purpose, &*connect).await });
                    }
                    // For example, too many open files. That can get better.
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
                }
            }
        });
        Ok(Self { address, task })
    }

    pub fn number(&self) -> u16 {
        self.address.port()
    }

    /// Waits until the port is free again.
    pub async fn close(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut program: TcpStream, purpose: &Purpose, connect: &impl Connect) {
    let _ = program.set_nodelay(true);
    let far = match purpose {
        Purpose::Socks5 => socks::greet(&mut program, connect).await,
        Purpose::Forward { host, port } => connect.connect(host, *port).await,
    };
    if let Ok(mut far) = far {
        let _ = copy_bidirectional(&mut program, &mut far).await;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::timeout;

    use super::*;

    /// Knows one host, which repeats what it hears.
    struct Echo(u16);

    impl Connect for Echo {
        type Stream = TcpStream;

        async fn connect(&self, host: &str, port: u16) -> io::Result<TcpStream> {
            match (host, port) {
                ("db1.corp.test" | "10.20.0.5" | "fd00::5", 5432) => {
                    TcpStream::connect((Ipv4Addr::LOCALHOST, self.0)).await
                }
                ("closed", _) => Err(io::ErrorKind::ConnectionRefused.into()),
                _ => Err(io::ErrorKind::HostUnreachable.into()),
            }
        }
    }

    async fn echo() -> Arc<Echo> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let (mut read, mut write) = stream.split();
                    let _ = tokio::io::copy(&mut read, &mut write).await;
                });
            }
        });
        Arc::new(Echo(port))
    }

    async fn talk(port: u16, send: &[u8], expected: &[u8]) -> TcpStream {
        let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))
            .await
            .unwrap();
        stream.write_all(send).await.unwrap();
        hear(&mut stream, expected).await;
        stream
    }

    async fn hear(stream: &mut TcpStream, expected: &[u8]) {
        let mut heard = vec![0; expected.len()];
        timeout(Duration::from_secs(5), stream.read_exact(&mut heard))
            .await
            .expect("no answer")
            .unwrap();
        assert_eq!(heard, expected);
    }

    async fn is_over(mut stream: TcpStream) {
        let mut rest = Vec::new();
        let end = timeout(Duration::from_secs(5), stream.read_to_end(&mut rest)).await;
        assert!(end.is_ok(), "it stays open");
        assert_eq!(rest, []);
    }

    const HELLO: &[u8] = &[5, 1, 0];
    const WELCOME: &[u8] = &[5, 0];

    fn request(command: u8, kind: u8, address: &[u8], port: u16) -> Vec<u8> {
        [HELLO, &[5, command, 0, kind], address, &port.to_be_bytes()].concat()
    }

    fn answer(code: u8) -> Vec<u8> {
        [WELCOME, &[5, code, 0, 1, 0, 0, 0, 0, 0, 0]].concat()
    }

    #[tokio::test]
    async fn a_forward_leads_to_its_host() {
        let purpose = Purpose::Forward {
            host: "db1.corp.test".into(),
            port: 5432,
        };
        let port = Port::open(0, purpose.clone(), echo().await).await.unwrap();
        let number = port.number();
        let open = talk(number, b"select 1", b"select 1").await;

        assert!(
            Port::open(number, purpose.clone(), echo().await)
                .await
                .is_err()
        );
        port.close().await;
        is_over(open).await;
        // The port is free at once.
        Port::open(number, purpose, echo().await).await.unwrap();
    }

    #[tokio::test]
    async fn socks_reaches_names_and_addresses() {
        let port = Port::open(0, Purpose::Socks5, echo().await).await.unwrap();
        let name = b"\x0ddb1.corp.test";
        let v6 = "fd00::5".parse::<std::net::Ipv6Addr>().unwrap().octets();
        for (kind, address) in [(3, &name[..]), (1, &[10, 20, 0, 5]), (4, &v6)] {
            // Some programs send their data without a wait for the answer.
            let send = [request(1, kind, address, 5432), b"hello".to_vec()].concat();
            let expected = [answer(0), b"hello".to_vec()].concat();
            talk(port.number(), &send, &expected).await;
        }
    }

    #[tokio::test]
    async fn socks_says_what_is_wrong() {
        let port = Port::open(0, Purpose::Socks5, echo().await).await.unwrap();
        for (send, expected) in [
            (request(1, 3, b"\x06closed", 80), answer(5)),
            (request(1, 3, b"\x04gone", 80), answer(4)),
            // It cannot listen for others, and has no UDP.
            (request(2, 3, b"\x04gone", 80), answer(7)),
            (request(3, 1, &[0; 4], 0), answer(7)),
            (request(1, 9, &[], 80), [WELCOME, &answer(8)[2..]].concat()),
            // This program insists on a password.
            (vec![5, 1, 2], vec![5, 0xff]),
        ] {
            is_over(talk(port.number(), &send, &expected).await).await;
        }
        // Not SOCKS5 at all, for example a browser that was set up for HTTP.
        is_over(talk(port.number(), b"GET / HTTP/1.1\r\n\r\n", b"").await).await;
    }
}
