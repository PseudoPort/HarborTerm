//! One command over SSH. The real SSH part of the app comes with the tabs.

use std::io::{Write, stderr, stdout};
use std::path::PathBuf;
use std::sync::Arc;

use harborterm_vpn::Secret;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, load_secret_key};
use russh::{ChannelMsg, Disconnect, client};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::program::{ask_hidden, ask_yes};

type Error = Box<dyn std::error::Error + Send + Sync>;

pub struct Login {
    pub user: String,
    pub key: Option<PathBuf>,
    pub password: Option<Secret>,
    pub accept_host_key: Option<String>,
}

struct HostKey {
    accept: Option<String>,
}

impl client::Handler for HostKey {
    type Error = Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            eprintln!("The host has a certificate, which this tool can not check.");
            return Ok(false);
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        println!("SSH host key: {} {fingerprint}", key.algorithm());
        Ok(match &self.accept {
            Some(expected) => *expected == fingerprint,
            None => ask_yes("Is this the right host?"),
        })
    }
}

/// Returns the exit code of the command.
pub async fn run<S>(stream: S, login: Login, command: &str) -> Result<u32, Error>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let config = Arc::new(client::Config::default());
    let host_key = HostKey {
        accept: login.accept_host_key,
    };
    let mut session = client::connect_stream(config, stream, host_key).await?;

    let result = match login.key {
        Some(file) => {
            let key = match load_secret_key(&file, None) {
                Err(russh::keys::Error::KeyIsEncrypted) => {
                    let password = ask_hidden("Password of the key file: ")?;
                    load_secret_key(&file, Some(&password))?
                }
                key => key?,
            };
            let hash = session.best_supported_rsa_hash().await?.flatten();
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            session.authenticate_publickey(login.user, key).await?
        }
        None => {
            let password = match login.password {
                Some(password) => password,
                None => ask_hidden("SSH password: ")?,
            };
            session
                .authenticate_password(login.user, password.as_str())
                .await?
        }
    };
    if !result.success() {
        return Err("the SSH server did not accept the sign-in".into());
    }
    println!("SSH sign-in works. Running: {command}");

    let mut channel = session.channel_open_session().await?;
    channel.exec(true, command).await?;
    let mut code = None;
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => stdout().write_all(&data)?,
            ChannelMsg::ExtendedData { data, .. } => stderr().write_all(&data)?,
            ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
            _ => {}
        }
    }
    stdout().flush()?;
    session
        .disconnect(Disconnect::ByApplication, "", "en")
        .await?;
    code.ok_or_else(|| "the SSH connection ended before the command did".into())
}
