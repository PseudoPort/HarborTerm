//! The open terminals, and what the page can do with them. The open file
//! browsers are here too, because they share the sign-in.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use harborterm_local::LocalShell;
use harborterm_ssh::{Dialer, Files, Input, KnownHosts, Link, Shell, Size, Target};
use harborterm_store::Host;
use tauri::State;
use tauri::ipc::{Channel, InvokeResponseBody};
use tokio::sync::mpsc;

use crate::App;
use crate::files::Browser;
use crate::pane::{Answer, Pane};

pub struct Shells {
    known_hosts: Arc<KnownHosts>,
    dialer: Arc<dyn Dialer>,
    open: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    last: u32,
    shells: HashMap<u32, (AnyShell, Arc<Pane>)>,
    browsers: HashMap<u32, (Arc<Link>, Browser)>,
}

enum AnyShell {
    OnHost(Shell),
    Local(LocalShell),
}

impl AnyShell {
    fn link(&self) -> Option<&Arc<Link>> {
        match self {
            Self::OnHost(shell) => Some(shell.link()),
            Self::Local(_) => None,
        }
    }

    fn input(&self) -> mpsc::Sender<Input> {
        match self {
            Self::OnHost(shell) => shell.input(),
            Self::Local(shell) => shell.input(),
        }
    }

    fn resize(&self, size: Size) {
        match self {
            Self::OnHost(shell) => shell.resize(size),
            Self::Local(shell) => shell.resize(size),
        }
    }
}

impl Shells {
    pub fn new(known_hosts: Arc<KnownHosts>, dialer: Arc<dyn Dialer>) -> Self {
        Self {
            known_hosts,
            dialer,
            open: Mutex::default(),
        }
    }

    pub fn close_all(&self) {
        let mut open = self.lock();
        open.shells.clear();
        open.browsers.clear();
    }

    fn lock(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shells and files on the same host share one sign-in.
    fn link(&self, open: &Open, target: Target) -> Arc<Link> {
        let shells = open.shells.values().filter_map(|(shell, _)| shell.link());
        let browsers = open.browsers.values().map(|(link, _)| link);
        shells
            .chain(browsers)
            .find(|link| *link.target() == target)
            .cloned()
            .unwrap_or_else(|| {
                let link = Link::new(target, self.known_hosts.clone(), self.dialer.clone());
                Arc::new(link)
            })
    }

    pub fn open_files(&self, target: Target, pane: Arc<Pane>) -> u32 {
        let mut open = self.lock();
        let link = self.link(&open, target);
        let browser = Browser::new(Files::new(link.clone(), pane.clone()), pane);
        open.last += 1;
        let id = open.last;
        open.browsers.insert(id, (link, browser));
        id
    }

    pub fn close_files(&self, id: u32) {
        self.lock().browsers.remove(&id);
    }

    pub fn with_files<T>(&self, id: u32, act: impl FnOnce(&Browser) -> T) -> Option<T> {
        let open = self.lock();
        open.browsers.get(&id).map(|(_, browser)| act(browser))
    }

    /// Without a target, the shell runs on this computer.
    fn open(&self, target: Option<Target>, pane: Arc<Pane>, size: Size) -> u32 {
        let mut open = self.lock();
        let shell = match target {
            Some(target) => {
                let link = self.link(&open, target);
                AnyShell::OnHost(Shell::open(link, pane.clone(), size))
            }
            None => AnyShell::Local(LocalShell::open(pane.clone(), size)),
        };
        open.last += 1;
        let id = open.last;
        open.shells.insert(id, (shell, pane));
        id
    }

    /// The page can be a moment behind, so a closed shell is not a mistake.
    fn with<T>(&self, id: u32, act: impl FnOnce(&AnyShell, &Pane) -> T) -> Option<T> {
        let open = self.lock();
        open.shells.get(&id).map(|(shell, pane)| act(shell, pane))
    }

    async fn send(&self, id: u32, input: Input) {
        if let Some(sender) = self.with(id, |shell, _| shell.input()) {
            let _ = sender.send(input).await;
        }
    }
}

/// Without a host, the shell runs on this computer.
#[tauri::command]
pub async fn open_shell(
    app: State<'_, App>,
    host: Option<Host>,
    size: Size,
    events: Channel<InvokeResponseBody>,
) -> Result<u32, String> {
    let target = host.map(target).transpose()?;
    Ok(app.shells.open(target, Arc::new(Pane::new(events)), size))
}

pub fn target(host: Host) -> Result<Target, String> {
    Ok(Target {
        address: host.target().map_err(|e| e.to_string())?,
        command: Some(host.command).filter(|command| !command.is_empty()),
        keep_alive: Duration::from_secs(host.keep_alive.into()),
        way: host.way,
    })
}

#[tauri::command]
pub async fn close_shell(app: State<'_, App>, shell: u32) -> Result<(), String> {
    app.shells.lock().shells.remove(&shell);
    Ok(())
}

/// Answers when the shell has taken the text. The page waits for that, so that
/// key presses stay in order.
#[tauri::command]
pub async fn write_shell(app: State<'_, App>, shell: u32, data: Vec<u8>) -> Result<(), String> {
    app.shells.send(shell, Input::Data(data)).await;
    Ok(())
}

#[tauri::command]
pub async fn reconnect_shell(app: State<'_, App>, shell: u32) -> Result<(), String> {
    app.shells.send(shell, Input::Reconnect).await;
    Ok(())
}

#[tauri::command]
pub fn resize_shell(app: State<'_, App>, shell: u32, size: Size) {
    app.shells.with(shell, |shell, _| shell.resize(size));
}

/// The terminal has drawn this many bytes and can take more.
#[tauri::command]
pub fn shell_was_shown(app: State<'_, App>, shell: u32, bytes: usize) {
    app.shells.with(shell, |_, pane| pane.was_shown(bytes));
}

/// No answer means that the person has cancelled.
#[tauri::command]
pub fn answer_shell(app: State<'_, App>, shell: u32, question: u32, answer: Option<Answer>) {
    app.shells
        .with(shell, |_, pane| pane.answer(question, answer));
}
