//! Files on a host, over SFTP.

use std::cmp::Reverse;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use russh::ChannelMsg;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::client::fs::Metadata;
use russh_sftp::client::{Config, SftpSession};
use russh_sftp::protocol::{FileType, StatusCode};
use serde::Serialize;
use tokio::sync::{Mutex, OnceCell};
use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::link::Connection;
use crate::{Cause, Error, Link, Prompt};

/// How long the host may take to start with files, or to answer one request.
const PATIENCE: Duration = Duration::from_secs(20);
const REQUEST_SECONDS: u64 = 60;

/// Writes that may be on the way at once. Fewer are slow over a long distance,
/// and more could wait too long for their answer on a slow line.
const WRITES: usize = 32;
const WRITE_SIZE: u32 = 32 * 1024;
/// The most bytes that we have sent without knowing that they arrived.
pub(crate) const ON_THE_WAY: u64 = WRITES as u64 * WRITE_SIZE as u64;

/// What SHA-256 makes of nothing. It shows that a command does what we expect.
const HASH_OF_NOTHING: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    /// The whole path, without shortcuts such as `..`.
    pub path: String,
    /// Missing at the top.
    pub parent: Option<String>,
    /// Folders come first.
    pub entries: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    /// A link counts as what it leads to.
    pub kind: Kind,
    pub size: u64,
    /// Seconds since 1970.
    pub changed: Option<u64>,
    /// In the form `rwxr-xr-x`.
    pub rights: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Folder,
    File,
    /// A device, for example, or a link that leads nowhere.
    Other,
}

impl Folder {
    pub(crate) fn new(path: String, parent: Option<String>, mut entries: Vec<Entry>) -> Self {
        entries.sort_by_cached_key(|entry| {
            let is_folder = entry.kind == Kind::Folder;
            (Reverse(is_folder), entry.name.to_lowercase())
        });
        Self {
            path,
            parent,
            entries,
        }
    }
}

/// The files of one host. It connects when somebody needs it, and again after
/// the connection got lost.
pub struct Files {
    prompt: Arc<dyn Prompt>,
    state: Mutex<State>,
}

struct State {
    link: Arc<Link>,
    session: Option<Arc<Session>>,
}

impl Files {
    pub fn new(link: Arc<Link>, prompt: Arc<dyn Prompt>) -> Self {
        Self {
            prompt,
            state: Mutex::new(State {
                link,
                session: None,
            }),
        }
    }

    /// An empty path is the home folder.
    pub async fn list(&self, path: &str) -> Result<Folder, Error> {
        // The first try can find out that the connection is gone.
        match self.session(Cause::Person).await?.list(path).await {
            Err(Error::Lost) => self.session(Cause::Person).await?.list(path).await,
            result => result,
        }
    }

    pub async fn create_folder(&self, folder: &str, name: &str) -> Result<(), Error> {
        check_name(name)?;
        let path = join(folder, name);
        let session = self.session(Cause::Person).await?;
        session.explain(&path, session.sftp.create_dir(path.as_str()).await)
    }

    pub async fn is_connected(&self) -> bool {
        self.open_session().await.is_some()
    }

    /// The session that works right now, if there is one.
    pub(crate) async fn open_session(&self) -> Option<Arc<Session>> {
        let state = self.state.lock().await;
        state.session.clone().filter(|session| !session.is_closed())
    }

    /// The working session, or a new one. Only one caller connects.
    pub(crate) async fn session(&self, cause: Cause) -> Result<Arc<Session>, Error> {
        let mut state = self.state.lock().await;
        if let Some(session) = &state.session
            && !session.is_closed()
        {
            return Ok(session.clone());
        }
        state.session = None;
        let connection = state.link.connection(self.prompt.clone(), cause).await?;
        let is_first = connection.is_first_shell();
        let session = match Session::open(connection).await {
            // Some gateways allow only one shell for each connection.
            Err(_) if !is_first => {
                state.link = Arc::new(state.link.separate().await);
                let connection = state.link.connection(self.prompt.clone(), cause).await?;
                Session::open(connection).await?
            }
            session => session?,
        };
        Ok(state.session.insert(Arc::new(session)).clone())
    }
}

pub(crate) struct Session {
    pub sftp: SftpSession,
    connection: Arc<Connection>,
    is_broken: AtomicBool,
    /// The command that prints a SHA-256 checksum on this host, if there is one.
    hasher: OnceCell<Option<&'static str>>,
}

impl Session {
    async fn open(connection: Arc<Connection>) -> Result<Self, Error> {
        let start = async {
            let mut channel = connection.open_session().await?;
            channel.request_subsystem(true, "sftp").await?;
            loop {
                match channel.wait().await {
                    Some(ChannelMsg::Success) => break,
                    None | Some(ChannelMsg::Failure | ChannelMsg::Eof | ChannelMsg::Close) => {
                        return Err(Error::NoFiles("The host".into()));
                    }
                    Some(_) => {}
                }
            }
            let config = Config {
                max_concurrent_reads: 64,
                max_concurrent_writes: WRITES,
                max_write_packet_len: WRITE_SIZE,
                request_timeout_secs: REQUEST_SECONDS,
                ..Default::default()
            };
            SftpSession::new_with_config(channel.into_stream(), config)
                .await
                .map_err(|_| Error::NoFiles("The host".into()))
        };
        let sftp = timeout(PATIENCE, start)
            .await
            .map_err(|_| Error::NoFiles("The host".into()))??;
        Ok(Self {
            sftp,
            connection,
            is_broken: AtomicBool::new(false),
            hasher: OnceCell::new(),
        })
    }

    fn is_closed(&self) -> bool {
        self.is_broken.load(Ordering::Relaxed) || self.connection.is_closed()
    }

    async fn list(self: Arc<Self>, path: &str) -> Result<Folder, Error> {
        let asked = if path.is_empty() { "." } else { path };
        let path = self.explain(asked, self.sftp.canonicalize(asked).await)?;
        let found = self.explain(&path, self.sftp.read_dir(path.as_str()).await)?;
        let mut entries = Vec::new();
        let mut links = JoinSet::new();
        for item in found {
            let (name, metadata) = (item.file_name(), item.metadata());
            if metadata.is_symlink() {
                let (session, path) = (self.clone(), item.path());
                links.spawn(async move { (name, session.sftp.metadata(path).await.ok()) });
            } else {
                entries.push(entry(name, &metadata));
            }
        }
        while let Some(Ok((name, metadata))) = links.join_next().await {
            entries.push(match metadata {
                Some(metadata) => entry(name, &metadata),
                None => entry(name, &Metadata::empty()),
            });
        }
        Ok(Folder::new(path.clone(), parent(&path), entries))
    }

    /// Nothing there is not a mistake here.
    pub async fn metadata(&self, path: &str) -> Result<Option<Metadata>, Error> {
        match self.sftp.metadata(path).await {
            Err(SftpError::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                Ok(None)
            }
            result => self.explain(path, result).map(Some),
        }
    }

    /// The host can say no, or the connection can be gone.
    pub fn explain<T>(&self, path: &str, result: Result<T, SftpError>) -> Result<T, Error> {
        result.map_err(|error| {
            let reason = match error {
                SftpError::Status(status) => match status.status_code {
                    StatusCode::NoSuchFile => "There is no such file or folder.".to_owned(),
                    StatusCode::PermissionDenied => "The host does not allow this.".to_owned(),
                    _ => format!("The host refused this ({}).", status.error_message),
                },
                SftpError::Limited(reason) => reason,
                _ => {
                    self.is_broken.store(true, Ordering::Relaxed);
                    return Error::Lost;
                }
            };
            Error::Path {
                path: path.to_owned(),
                reason,
            }
        })
    }

    /// The same for reading and writing.
    pub fn explain_io<T>(&self, path: &str, result: io::Result<T>) -> Result<T, Error> {
        result.or_else(|error| match error.downcast::<SftpError>() {
            Ok(error) => self.explain(path, Err(error)),
            Err(error) => Err(Error::Path {
                path: path.to_owned(),
                reason: format!("The host refused this ({error})."),
            }),
        })
    }

    pub async fn has_checksums(&self) -> bool {
        self.hasher().await.is_some()
    }

    async fn hasher(&self) -> Option<&'static str> {
        *self
            .hasher
            .get_or_init(|| async {
                for tool in ["sha256sum", "shasum -a 256"] {
                    // A host can run a menu in place of our command.
                    let answer = timeout(PATIENCE, self.hash_with(tool, "/dev/null")).await;
                    if answer.ok().flatten().as_deref() == Some(HASH_OF_NOTHING) {
                        return Some(tool);
                    }
                }
                None
            })
            .await
    }

    /// The host reads the file by itself, so this also finds what the disk of
    /// the host did wrong. `None` when the host cannot do that.
    pub async fn checksum(&self, path: &str) -> Result<Option<String>, Error> {
        let Some(tool) = self.hasher().await else {
            return Ok(None);
        };
        match self.hash_with(tool, path).await {
            None if self.is_closed() => Err(Error::Lost),
            answer => Ok(answer),
        }
    }

    async fn hash_with(&self, tool: &str, path: &str) -> Option<String> {
        let mut channel = self.connection.open_session().await.ok()?;
        let command = format!("{tool} < {}", quote(path));
        channel.exec(true, command).await.ok()?;
        let mut output = Vec::new();
        while let Some(message) = channel.wait().await {
            match message {
                ChannelMsg::Data { data } if output.len() < 1024 => output.extend_from_slice(&data),
                ChannelMsg::Failure | ChannelMsg::Close => break,
                _ => {}
            }
        }
        let output = String::from_utf8(output).ok()?;
        let hash = output.split_whitespace().next()?.to_ascii_lowercase();
        let is_hash = hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit());
        is_hash.then_some(hash)
    }
}

fn entry(name: String, metadata: &Metadata) -> Entry {
    Entry {
        name,
        kind: match metadata.file_type() {
            FileType::Dir => Kind::Folder,
            FileType::File => Kind::File,
            FileType::Symlink | FileType::Other => Kind::Other,
        },
        size: metadata.len(),
        changed: metadata.mtime.map(u64::from),
        rights: metadata
            .permissions
            .map(|_| metadata.permissions().to_string()),
    }
}

/// For the shell of the host.
fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', r"'\''"))
}

pub(crate) fn join(folder: &str, name: &str) -> String {
    let slash = if folder.ends_with('/') { "" } else { "/" };
    format!("{folder}{slash}{name}")
}

fn parent(path: &str) -> Option<String> {
    let (before, name) = path.trim_end_matches('/').rsplit_once('/')?;
    (!name.is_empty()).then(|| if before.is_empty() { "/" } else { before }.to_owned())
}

/// A name must stay inside its folder. A bad host could send `../.ssh/config`
/// and overwrite a file that nobody asked for.
pub(crate) fn check_name(name: &str) -> Result<(), Error> {
    let is_bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\0'])
        || (cfg!(windows)
            && (name.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                || name.ends_with(['.', ' '])));
    if is_bad {
        return Err(Error::Path {
            path: name.to_owned(),
            reason: "This name cannot be used here.".into(),
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_for_the_shell_of_the_host() {
        assert_eq!(quote("/srv/a b"), "'/srv/a b'");
        assert_eq!(quote("/srv/it's $HOME"), r"'/srv/it'\''s $HOME'");
    }

    #[test]
    fn names_that_leave_the_folder() {
        for bad in ["", ".", "..", "../x", "a/b", "/etc/passwd"] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
        for good in ["a", "a b", ".profile", "a..b", "-rf"] {
            assert!(check_name(good).is_ok(), "{good}");
        }
    }

    #[test]
    fn the_way_up() {
        assert_eq!(parent("/srv/site").as_deref(), Some("/srv"));
        assert_eq!(parent("/srv").as_deref(), Some("/"));
        assert_eq!(parent("/"), None);
        assert_eq!(join("/", "srv"), "/srv");
        assert_eq!(join("/srv", "site"), "/srv/site");
    }
}
