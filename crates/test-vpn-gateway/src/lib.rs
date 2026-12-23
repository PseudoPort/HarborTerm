//! A small VPN gateway for tests. It speaks as much of the AnyConnect protocol
//! as OpenConnect needs, and it runs without administrator rights, because the
//! network behind it is only another copy of our in-app network stack.
//!
//! All addresses are from 198.18.0.0/15, which is reserved for tests:
//!
//! | Address | What it is |
//! | --- | --- |
//! | 198.18.77.10 | The one host, also `db1.corp.test` and `main.db.test` |
//! | 198.18.77.53 | The name server |
//! | 198.18.88.x | The addresses that a VPN client gets |

mod sign_in;
mod tunnel;
mod web;

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::crypto::ring;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

use crate::sign_in::SignIn;
use crate::tunnel::Sessions;
pub use crate::web::{Landing, sign_in_like_a_browser};

pub const USER: &str = "tester";
pub const HOST: Ipv4Addr = Ipv4Addr::new(198, 18, 77, 10);
pub const HOST_NAMES: [&str; 2] = ["db1.corp.test", "main.db.test"];
pub const NAME_SERVER: Ipv4Addr = Ipv4Addr::new(198, 18, 77, 53);

/// What the gateway asks for, and how it behaves.
#[derive(Clone, Default)]
pub struct Rules {
    pub password: String,
    /// A one-time code, asked on a form of its own after the password.
    pub code: Option<String>,
    /// With more than one, the gateway asks for the group first.
    pub groups: Vec<String>,
    /// The group that it has marked for somebody who does not pick one.
    pub usual_group: Option<String>,
    /// The field for the code is hidden, as on a page for browsers.
    pub has_hidden_code: bool,
    /// How long a session may last. The gateway says so at the start.
    pub time_limit: Option<Duration>,
    /// Ports of the host behind the gateway, and where on this computer the
    /// connections to them really go.
    pub ports: HashMap<u16, u16>,
    /// The gateway does not say what is behind it.
    pub silent: bool,
    /// The person signs in on a web page instead.
    pub web: Option<WebSignIn>,
    /// The gateway lets nobody in, and answers like this.
    pub refusal: Option<Refusal>,
}

/// How a server says no without a form. OpenConnect has the same words for all
/// of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// Every page leads to this one, which is for browsers.
    WebPage(&'static str),
    /// It has only a page for browsers, and an error for VPN programs.
    NotForPrograms,
    /// It ends the sign-in after the password, with these words or none.
    AfterPassword(&'static str),
    /// It wants to check the computer with a program of Cisco.
    Scan,
    /// It wants to see a certificate of the client.
    Certificate,
}

/// Where a gateway wants its web page to be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebSignIn {
    /// In the person's own browser.
    Browser,
    /// In a window of the VPN program.
    Window,
}

pub struct TestGateway {
    address: SocketAddr,
    fingerprint: String,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

struct Shared {
    rules: Rules,
    sign_in: Mutex<SignIn>,
    sessions: Mutex<Sessions>,
    sign_ins: AtomicUsize,
    tunnels: AtomicUsize,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TestGateway {
    /// Port 0 picks a free one.
    pub async fn start(port: u16, rules: Rules) -> io::Result<Self> {
        let certified = rcgen::generate_simple_self_signed(["vpn.corp.test".to_owned()])
            .map_err(io::Error::other)?;
        let key = certified.signing_key.serialize_der();
        let public_key = rcgen::PublicKeyData::subject_public_key_info(&certified.signing_key);
        let fingerprint = format!(
            "pin-sha256:{}",
            BASE64_STANDARD.encode(Sha256::digest(public_key))
        );
        #[expect(
            deprecated,
            reason = "a test on this computer needs no post-quantum keys"
        )]
        let provider = ring::default_provider();
        let config = ServerConfig::builder_with_provider(Arc::new(provider))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_no_client_auth()
            .with_single_cert(
                vec![certified.cert.der().clone()],
                PrivateKeyDer::Pkcs8(key.into()),
            )
            .map_err(io::Error::other)?;
        let acceptor = TlsAcceptor::from(Arc::new(config));

        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let address = listener.local_addr()?;
        let web = web::listen().await?;
        let web_address = web.local_addr()?;
        let shared = Arc::new(Shared {
            rules,
            sign_in: Mutex::new(SignIn::new(web_address)),
            sessions: Mutex::default(),
            sign_ins: AtomicUsize::new(0),
            tunnels: AtomicUsize::new(0),
        });
        let task = tokio::spawn({
            let shared = shared.clone();
            let pages = web::serve(shared.clone(), web);
            let gateway = async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let (shared, acceptor) = (shared.clone(), acceptor.clone());
                    tokio::spawn(async move {
                        let _ = stream.set_nodelay(true);
                        // A client may hang up at any time.
                        if let Ok(stream) = acceptor.accept(stream).await {
                            let _ = serve(&shared, stream).await;
                        }
                    });
                }
            };
            async { tokio::join!(gateway, pages).0 }
        });
        Ok(Self {
            address,
            fingerprint,
            shared,
            task,
        })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// The certificate, the way OpenConnect shows it.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// How often somebody got in.
    pub fn sign_ins(&self) -> usize {
        self.shared.sign_ins.load(Ordering::SeqCst)
    }

    /// How often a tunnel came up. More than the sign-ins after a reconnect.
    pub fn tunnels(&self) -> usize {
        self.shared.tunnels.load(Ordering::SeqCst)
    }

    /// How many sessions can still be used.
    pub fn sessions(&self) -> usize {
        lock(&self.shared.sessions).count()
    }

    /// Forgets every session. The next connection has to sign in again.
    pub fn end_sessions(&self) {
        lock(&self.shared.sessions).clear();
    }
}

impl Drop for TestGateway {
    fn drop(&mut self) {
        self.task.abort();
        lock(&self.shared.sessions).clear();
    }
}

struct Request {
    line: String,
    headers: HashMap<String, String>,
    body: String,
}

impl Request {
    async fn read(stream: &mut (impl AsyncBufReadExt + Unpin)) -> io::Result<Option<Self>> {
        let mut lines = Vec::new();
        loop {
            let mut line = String::new();
            if stream.read_line(&mut line).await? == 0 {
                return Ok(None);
            }
            match line.trim_end() {
                "" => break,
                line => lines.push(line.to_owned()),
            }
        }
        let mut lines = lines.into_iter();
        let Some(line) = lines.next() else {
            return Ok(None);
        };
        let headers: HashMap<_, _> = lines
            .filter_map(|line| {
                let (name, value) = line.split_once(':')?;
                Some((name.to_ascii_lowercase(), value.trim().to_owned()))
            })
            .collect();
        let length = headers.get("content-length").map(|length| length.parse());
        let length: usize = length.transpose().map_err(io::Error::other)?.unwrap_or(0);
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await?;
        Ok(Some(Self {
            line,
            headers,
            body: String::from_utf8_lossy(&body).into_owned(),
        }))
    }

    fn cookie(&self, name: &str) -> Option<&str> {
        self.headers.get("cookie")?.split(';').find_map(|cookie| {
            let (found, value) = cookie.trim().split_once('=')?;
            (found == name).then_some(value)
        })
    }
}

fn found(kind: &str, content: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n{content}",
        content.len()
    )
}

impl Refusal {
    /// `None` when the gateway goes on as usual.
    fn answer(self, request: &Request) -> Option<String> {
        let mut line = request.line.split(' ');
        let is_post = line.next() == Some("POST");
        let page = line.next().unwrap_or_default();
        let web_page = || {
            found(
                "text/html; charset=utf-8",
                "<html><body>Hello</body></html>",
            )
        };
        let complete = |error: &str| {
            let error = format!("<error id=\"15\">{error}</error>");
            found("text/xml", &sign_in::page("complete", &error))
        };
        match self {
            Self::WebPage(goal) if page == goal => Some(web_page()),
            Self::WebPage(goal) => Some(format!(
                "HTTP/1.1 302 Found\r\nLocation: {goal}\r\nContent-Length: 0\r\n\r\n"
            )),
            Self::NotForPrograms if is_post => {
                Some("HTTP/1.1 404 Not Found\r\nContent-Length: 2\r\n\r\nno".into())
            }
            Self::NotForPrograms => Some(web_page()),
            Self::AfterPassword(words) => {
                let is_answer = request.body.contains("type=\"auth-reply\"");
                is_answer.then(|| match words {
                    "" => found("text/xml", &sign_in::page("complete", "")),
                    words => complete(words),
                })
            }
            Self::Scan => {
                let scan = "<auth id=\"main\"/><host-scan><host-scan-ticket>1</host-scan-ticket>\
                    <host-scan-token>2</host-scan-token>\
                    <host-scan-base-uri>/scan</host-scan-base-uri>\
                    <host-scan-wait-uri>/wait</host-scan-wait-uri></host-scan>";
                Some(found("text/xml", &sign_in::page("auth-request", scan)))
            }
            Self::Certificate if request.body.contains("client-cert-fail") => {
                Some(complete("Certificate Validation Failure"))
            }
            Self::Certificate if is_post => {
                let question = sign_in::page("auth-request", "<client-cert-request/>");
                Some(found("text/xml", &question))
            }
            Self::Certificate => Some(web_page()),
        }
    }
}

async fn serve(
    shared: &Arc<Shared>,
    stream: tokio_rustls::server::TlsStream<tokio::net::TcpStream>,
) -> io::Result<()> {
    let mut stream = BufReader::new(stream);
    while let Some(request) = Request::read(&mut stream).await? {
        if request.line.starts_with("CONNECT /CSCOSSLC/tunnel ") {
            let cookie = request.cookie("webvpn").unwrap_or_default();
            return tunnel::run(shared, stream, cookie).await;
        }
        let refused = shared.rules.refusal.and_then(|how| how.answer(&request));
        let answer = if let Some(refused) = refused {
            refused
        } else if request.line.starts_with("POST ") {
            let key = request.headers.get("x-anyconnect-strap-dh-pubkey");
            let key = key.map(String::as_str).unwrap_or_default();
            let (answer, cookie) = lock(&shared.sign_in).answer(&shared.rules, &request.body, key);
            if let Some(cookie) = cookie {
                shared.sign_ins.fetch_add(1, Ordering::SeqCst);
                lock(&shared.sessions).add(cookie, &shared.rules)?;
            }
            found("text/xml", &answer)
        } else {
            "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_owned()
        };
        stream.write_all(answer.as_bytes()).await?;
        stream.flush().await?;
    }
    Ok(())
}
