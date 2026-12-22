//! The open terminals, and what the page can do with them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use harborterm_ssh::{Input, KnownHosts, Link, Shell, Size, Target};
use harborterm_store::Host;
use tauri::State;
use tauri::ipc::{Channel, InvokeResponseBody};

use crate::App;
use crate::pane::{Answer, Pane};

pub struct Shells {
    known_hosts: Arc<KnownHosts>,
    open: Mutex<Open>,
}

#[derive(Default)]
struct Open {
    last: u32,
    shells: HashMap<u32, (Shell, Arc<Pane>)>,
}

impl Shells {
    pub fn new(known_hosts: Arc<KnownHosts>) -> Self {
        Self {
            known_hosts,
            open: Mutex::default(),
        }
    }

    pub fn close_all(&self) {
        self.lock().shells.clear();
    }

    fn lock(&self) -> MutexGuard<'_, Open> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Shells on the same host share one sign-in.
    fn open(&self, target: Target, pane: Arc<Pane>, size: Size) -> u32 {
        let mut open = self.lock();
        let link = open
            .shells
            .values()
            .map(|(shell, _)| shell.link())
            .find(|link| *link.target() == target)
            .cloned()
            .unwrap_or_else(|| Arc::new(Link::new(target, self.known_hosts.clone())));
        let shell = Shell::open(link, pane.clone(), size);
        open.last += 1;
        let id = open.last;
        open.shells.insert(id, (shell, pane));
        id
    }

    /// The page can be a moment behind, so a closed shell is not a mistake.
    fn with<T>(&self, id: u32, act: impl FnOnce(&Shell, &Pane) -> T) -> Option<T> {
        let open = self.lock();
        open.shells.get(&id).map(|(shell, pane)| act(shell, pane))
    }

    async fn send(&self, id: u32, input: Input) {
        if let Some(sender) = self.with(id, |shell, _| shell.input()) {
            let _ = sender.send(input).await;
        }
    }
}

#[tauri::command]
pub async fn open_shell(
    app: State<'_, App>,
    host: Host,
    size: Size,
    events: Channel<InvokeResponseBody>,
) -> Result<u32, String> {
    let target = Target {
        address: host.target().map_err(|e| e.to_string())?,
        command: Some(host.command).filter(|command| !command.is_empty()),
        keep_alive: Duration::from_secs(host.keep_alive.into()),
    };
    let pane = Arc::new(Pane::new(events));
    Ok(app.shells.open(target, pane, size))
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
