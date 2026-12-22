//! A small SSH server for tests. It never starts a program, except for the
//! SFTP server that a test names in its rules.
//!
//! Its shell knows a few commands: `size` prints the size of the terminal,
//! `count 5` prints five numbered lines, `hostname` greets and `exit 3` ends
//! with code 3. `send 20`, without a terminal, sends 20 MB.
//!
//! With a folder in its rules, it also offers the files in it over SFTP.

mod files;

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use russh::keys::{Algorithm, HashAlg, PrivateKey, PublicKey};
use russh::server::{
    Auth, ChannelOpenHandle, Handle, Msg, PublicKeyOffer, Response, Server as _, Session,
    VerifiedPublicKey,
};
use russh::{Channel, ChannelId, ChannelOpenFailure, MethodKind, MethodSet, Pty, server};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinHandle};

pub const USER: &str = "tester";

/// Who may come in. With nothing set, nobody can.
#[derive(Clone, Default)]
pub struct Rules {
    pub password: Option<String>,
    pub key: Option<PublicKey>,
    /// A one-time code, asked after the password in the same conversation.
    pub code: Option<String>,
    pub shells: Shells,
    /// This folder is the whole disk of the host.
    pub files: Option<PathBuf>,
    /// Answers in place of our own SFTP, such as the one from OpenSSH. It sees
    /// the whole disk of this computer, so `files` has to be `/`.
    pub sftp_program: Option<PathBuf>,
    /// The host has no command for checksums.
    pub no_checksums: bool,
}

/// Which shells may run on one connection.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Shells {
    #[default]
    All,
    OneAtATime,
    /// Later ones end at once with code 1, also when the first one is gone.
    OnlyTheFirst,
    /// Every one ends at once with code 1.
    None,
}

impl Rules {
    fn methods(&self) -> MethodSet {
        let mut methods = MethodSet::empty();
        if self.key.is_some() {
            methods.push(MethodKind::PublicKey);
        }
        if self.code.is_some() {
            methods.push(MethodKind::KeyboardInteractive);
        } else if self.password.is_some() {
            methods.push(MethodKind::Password);
        }
        methods
    }

    fn answer(&self, accept: bool) -> Auth {
        if accept {
            return Auth::Accept;
        }
        // Like OpenSSH, allow another try. The library would not.
        Auth::Reject {
            proceed_with_methods: Some(self.methods()),
            partial_success: false,
        }
    }
}

pub struct TestServer {
    address: SocketAddr,
    host_key: PublicKey,
    sign_ins: Arc<AtomicUsize>,
    shells: Arc<()>,
    task: JoinHandle<()>,
}

impl TestServer {
    /// Port 0 picks a free one.
    pub async fn start(port: u16, rules: Rules) -> std::io::Result<Self> {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519)
            .map_err(std::io::Error::other)?;
        let host_key = key.public_key().clone();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await?;
        let address = listener.local_addr()?;

        let config = Arc::new(server::Config {
            keys: vec![key],
            methods: rules.methods(),
            auth_rejection_time: Duration::from_millis(20),
            nodelay: true,
            ..Default::default()
        });
        let sign_ins = Arc::<AtomicUsize>::default();
        let shells = Arc::new(());
        let mut server = Server {
            rules,
            sign_ins: sign_ins.clone(),
            shells: Arc::downgrade(&shells),
        };
        let task = tokio::spawn(async move {
            let _ = server.run_on_socket(config, &listener).await;
        });
        Ok(Self {
            address,
            host_key,
            sign_ins,
            shells,
            task,
        })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    pub fn host_key(&self) -> &PublicKey {
        &self.host_key
    }

    pub fn fingerprint(&self) -> String {
        self.host_key.fingerprint(HashAlg::Sha256).to_string()
    }

    /// How often somebody got in.
    pub fn sign_ins(&self) -> usize {
        self.sign_ins.load(Ordering::SeqCst)
    }

    /// How many shells are open now.
    pub fn shells(&self) -> usize {
        Arc::strong_count(&self.shells) - 1
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// A network cable that a test can pull out.
pub struct Cable {
    address: SocketAddr,
    connections: Arc<Mutex<Vec<AbortHandle>>>,
    plugged_in: Arc<std::sync::atomic::AtomicBool>,
    task: JoinHandle<()>,
}

impl Cable {
    pub async fn to(port: u16) -> std::io::Result<Self> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
        let address = listener.local_addr()?;
        let connections = Arc::<Mutex<Vec<AbortHandle>>>::default();
        let plugged_in = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (list, plugged) = (connections.clone(), plugged_in.clone());
        let task = tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                if !plugged.load(Ordering::SeqCst) {
                    continue;
                }
                let copy = tokio::spawn(async move {
                    if let Ok(mut far) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await {
                        let _ = tokio::io::copy_bidirectional(&mut near, &mut far).await;
                    }
                });
                list.lock().unwrap().push(copy.abort_handle());
            }
        });
        Ok(Self {
            address,
            connections,
            plugged_in,
            task,
        })
    }

    pub fn port(&self) -> u16 {
        self.address.port()
    }

    /// Ends every connection. New ones fail until it is plugged in again.
    pub fn pull(&self) {
        self.plugged_in.store(false, Ordering::SeqCst);
        for connection in self.connections.lock().unwrap().drain(..) {
            connection.abort();
        }
    }

    pub fn plug_in(&self) {
        self.plugged_in.store(true, Ordering::SeqCst);
    }
}

impl Drop for Cable {
    fn drop(&mut self) {
        self.pull();
        self.task.abort();
    }
}

#[derive(Clone)]
struct Server {
    rules: Rules,
    sign_ins: Arc<AtomicUsize>,
    shells: Weak<()>,
}

impl server::Server for Server {
    type Handler = Visitor;

    fn new_client(&mut self, _: Option<SocketAddr>) -> Visitor {
        Visitor {
            server: self.clone(),
            password_was_right: false,
            had_a_shell: false,
            shells: HashMap::new(),
            channels: HashMap::new(),
        }
    }
}

struct Visitor {
    server: Server,
    password_was_right: bool,
    had_a_shell: bool,
    shells: HashMap<ChannelId, Shell>,
    /// Those that do not have a job yet.
    channels: HashMap<ChannelId, Channel<Msg>>,
}

#[derive(Default)]
struct Shell {
    columns: u32,
    rows: u32,
    line: String,
    is_sftp: bool,
    /// Counts this shell while it is open.
    _open: Option<Arc<()>>,
}

impl server::Handler for Visitor {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, russh::Error> {
        let right = self.server.rules.password.as_deref() == Some(password);
        Ok(self.server.rules.answer(user == USER && right))
    }

    async fn auth_publickey(
        &mut self,
        user: &str,
        key: VerifiedPublicKey<'_>,
    ) -> Result<Auth, russh::Error> {
        let known = self.server.rules.key.as_ref();
        let right = known.is_some_and(|known| known.key_data() == key.public_key.key_data());
        Ok(self.server.rules.answer(user == USER && right))
    }

    async fn auth_publickey_offered(
        &mut self,
        user: &str,
        key: PublicKeyOffer<'_>,
    ) -> Result<Auth, russh::Error> {
        let known = self.server.rules.key.as_ref();
        let right = known.is_some_and(|known| known.key_data() == key.public_key.key_data());
        Ok(self.server.rules.answer(user == USER && right))
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _: &str,
        response: Option<Response<'a>>,
    ) -> Result<Auth, russh::Error> {
        let ask = |label: &'static str| Auth::Partial {
            name: "".into(),
            instructions: "Test host".into(),
            prompts: vec![(label.into(), false)].into(),
        };
        let Some(response) = response else {
            self.password_was_right = false;
            return Ok(ask("Password: "));
        };
        let given: Vec<_> = response.collect();
        let given = given.first().map_or(&[][..], |bytes| bytes);
        let rules = &self.server.rules;
        let is = |right: &Option<String>| {
            right
                .as_ref()
                .is_some_and(|right| right.as_bytes() == given)
        };
        if !self.password_was_right {
            self.password_was_right = is(&rules.password);
            return Ok(if self.password_was_right {
                ask("Verification code: ")
            } else {
                rules.answer(false)
            });
        }
        Ok(self.server.rules.answer(user == USER && is(&rules.code)))
    }

    async fn auth_succeeded(&mut self, _: &mut Session) -> Result<(), russh::Error> {
        self.server.sign_ins.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        if self.server.rules.shells == Shells::OneAtATime && !self.shells.is_empty() {
            reply
                .reject(ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return Ok(());
        }
        let shell = Shell {
            _open: self.server.shells.upgrade(),
            ..Shell::default()
        };
        self.shells.insert(channel.id(), shell);
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn channel_close(
        &mut self,
        channel: ChannelId,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        self.shells.remove(&channel);
        self.channels.remove(&channel);
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        let port = u16::try_from(port).unwrap_or(0);
        match TcpStream::connect((host, port)).await {
            Ok(mut stream) => {
                reply.accept().await;
                tokio::spawn(async move {
                    let mut channel = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut channel, &mut stream).await;
                });
            }
            Err(_) => reply.reject(ChannelOpenFailure::ConnectFailed).await,
        }
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _: &str,
        columns: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        self.resize(channel, columns, rows);
        session.channel_success(channel)
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        columns: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &mut Session,
    ) -> Result<(), russh::Error> {
        self.resize(channel, columns, rows);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        self.channels.remove(&channel);
        session.channel_success(channel)?;
        let is_first = !std::mem::replace(&mut self.had_a_shell, true);
        let may_run = match self.server.rules.shells {
            Shells::All | Shells::OneAtATime => true,
            Shells::OnlyTheFirst => is_first,
            Shells::None => false,
        };
        if may_run {
            return session.data(channel, &b"Welcome to the test host\r\n$ "[..]);
        }
        session.data(channel, &b"Your access has run out\r\n"[..])?;
        let handle = session.handle();
        tokio::spawn(async move { finish(&handle, channel, 1).await });
        Ok(())
    }

    async fn exec_request(
        &mut self,
        channel: ChannelId,
        command: &[u8],
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        self.channels.remove(&channel);
        session.channel_success(channel)?;
        let command = String::from_utf8_lossy(command).into_owned();
        let handle = session.handle();
        let rules = &self.server.rules;
        let disk = rules.files.clone().filter(|_| !rules.no_checksums);
        tokio::spawn(async move {
            let code = exec(&handle, channel, &command, disk).await;
            finish(&handle, channel, code).await;
        });
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        let stream = self.channels.remove(&channel);
        match (&self.server.rules.files, stream) {
            (Some(folder), Some(stream)) if name == "sftp" => {
                if let Some(shell) = self.shells.get_mut(&channel) {
                    shell.is_sftp = true;
                }
                session.channel_success(channel)?;
                let mut stream = stream.into_stream();
                let Some(program) = &self.server.rules.sftp_program else {
                    let files = files::Files::new(folder.clone());
                    russh_sftp::server::run(stream, files).await;
                    return Ok(());
                };
                let mut program = tokio::process::Command::new(program)
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()?;
                if let (Some(input), Some(output)) = (program.stdin.take(), program.stdout.take()) {
                    tokio::spawn(async move {
                        let mut pipes = tokio::io::join(output, input);
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut pipes).await;
                        drop(program);
                    });
                }
                Ok(())
            }
            _ => session.channel_failure(channel),
        }
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), russh::Error> {
        let shell = self.shells.get_mut(&channel);
        let Some(shell) = shell.filter(|shell| !shell.is_sftp) else {
            return Ok(());
        };
        for character in String::from_utf8_lossy(data).chars() {
            match character {
                '\r' => {
                    let line = std::mem::take(&mut shell.line);
                    session.data(channel, &b"\r\n"[..])?;
                    let mut words = line.split_whitespace();
                    let command = words.next();
                    let number = words.next().and_then(|word| word.parse().ok()).unwrap_or(0);
                    let output = match command {
                        None => String::new(),
                        Some("size") => format!("{} x {}\r\n", shell.columns, shell.rows),
                        Some("hostname") => "internal-test-host\r\n".into(),
                        Some("count") => (1..=number).map(|n| format!("line {n}\r\n")).collect(),
                        Some("exit") => {
                            let handle = session.handle();
                            tokio::spawn(async move { finish(&handle, channel, number).await });
                            return Ok(());
                        }
                        Some(other) => format!("{other}: not found\r\n"),
                    };
                    session.data(channel, output.into_bytes())?;
                    session.data(channel, &b"$ "[..])?;
                }
                '\x7f' => {
                    if shell.line.pop().is_some() {
                        session.data(channel, &b"\x08 \x08"[..])?;
                    }
                }
                '\x03' => {
                    shell.line.clear();
                    session.data(channel, &b"^C\r\n$ "[..])?;
                }
                _ => {
                    shell.line.push(character);
                    session.data(channel, character.to_string().into_bytes())?;
                }
            }
        }
        Ok(())
    }
}

impl Visitor {
    fn resize(&mut self, channel: ChannelId, columns: u32, rows: u32) {
        if let Some(shell) = self.shells.get_mut(&channel) {
            (shell.columns, shell.rows) = (columns, rows);
        }
    }
}

async fn exec(handle: &Handle, channel: ChannelId, command: &str, disk: Option<PathBuf>) -> u32 {
    match command.split_once(' ') {
        Some(("sha256sum", file)) if disk.is_some() => {
            let file = file.trim_start_matches("< ");
            match disk.and_then(|disk| files::checksum(&disk, file)) {
                Some(hash) => {
                    let _ = handle
                        .data(channel, format!("{hash}  -\n").into_bytes())
                        .await;
                    0
                }
                None => 1,
            }
        }
        None if command == "hostname" => {
            let _ = handle.data(channel, &b"internal-test-host\n"[..]).await;
            0
        }
        Some(("send", size)) => {
            let block: Vec<u8> = (0..1_000_000u32).map(|i| (i % 251) as u8).collect();
            for _ in 0..size.parse().unwrap_or(0) {
                if handle.data(channel, block.clone()).await.is_err() {
                    break;
                }
            }
            0
        }
        _ => 127,
    }
}

async fn finish(handle: &Handle, channel: ChannelId, code: u32) {
    let _ = handle.exit_status_request(channel, code).await;
    let _ = handle.eof(channel).await;
    let _ = handle.close(channel).await;
}
