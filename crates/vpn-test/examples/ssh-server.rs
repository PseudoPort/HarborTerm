//! A small SSH server for the test gateway. It knows two commands and never
//! starts a program.
//!
//! ssh-server PORT PUBLIC_KEY_FILE
//!
//! The password for `tester` comes from HARBORTERM_SSH_PASSWORD. The host key
//! is new every time, and its fingerprint is the first line of the output.

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKey, load_public_key};
use russh::server::{Auth, ChannelOpenHandle, Msg, Server, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, server};

const USER: &str = "tester";

#[derive(Clone)]
struct TestServer {
    password: Arc<str>,
    key: Arc<PublicKey>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let port = args.next().ok_or("which port?")?.parse()?;
    let key = load_public_key(args.next().ok_or("which public key?")?)?;
    let password = std::env::var("HARBORTERM_SSH_PASSWORD")?;

    let host_key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)?;
    println!("{}", host_key.public_key().fingerprint(HashAlg::Sha256));
    let config = Arc::new(server::Config {
        keys: vec![host_key],
        auth_rejection_time: std::time::Duration::from_millis(200),
        ..Default::default()
    });
    let mut server = TestServer {
        password: password.into(),
        key: Arc::new(key),
    };
    server
        .run_on_address(config, (Ipv4Addr::LOCALHOST, port))
        .await?;
    Ok(())
}

impl Server for TestServer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        self.clone()
    }
}

fn answer(accept: bool) -> Auth {
    if accept { Auth::Accept } else { Auth::reject() }
}

impl server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, russh::Error> {
        Ok(answer(user == USER && password == &*self.password))
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, russh::Error> {
        Ok(answer(
            user == USER && key.public_key.key_data() == self.key.key_data(),
        ))
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        reply.accept().await;
        Ok(())
    }

    /// `hostname` greets, and `send 20` sends 20 MB.
    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        session.channel_success(channel)?;
        let handle = session.handle();
        let command = String::from_utf8_lossy(command).into_owned();
        tokio::spawn(async move {
            let code = match command.split_once(' ') {
                None if command == "hostname" => {
                    let _ = handle.data(channel, &b"internal-test-host\n"[..]).await;
                    0
                }
                Some(("send", size)) => {
                    let block: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
                    for _ in 0..size.parse().unwrap_or(0) {
                        if handle.data(channel, block.clone()).await.is_err() {
                            return;
                        }
                    }
                    0
                }
                _ => 127,
            };
            let _ = handle.exit_status_request(channel, code).await;
            let _ = handle.eof(channel).await;
            let _ = handle.close(channel).await;
        });
        Ok(())
    }
}
