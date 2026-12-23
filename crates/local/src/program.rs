//! A shell in a terminal of the system. These calls can block, so each
//! direction has a thread of its own.

use std::io::{ErrorKind, Read, Write};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use harborterm_ssh::Size;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{mpsc, watch};
use tokio::time::sleep;

/// A program that the shell has left behind can hold the terminal open. Nobody
/// waits for it any longer than this.
const LAST_WORDS: Duration = Duration::from_secs(1);

pub struct Program {
    /// Normally ends with the shell.
    pub output: mpsc::Receiver<Vec<u8>>,
    pub typed: mpsc::Sender<Vec<u8>>,
    pub console: Console,
    pub shell: Shell,
}

impl Program {
    pub async fn start(command: CommandBuilder, size: Size) -> Result<Self, String> {
        let start = tokio::task::spawn_blocking(move || start(command, size));
        start.await.unwrap_or_else(|error| Err(error.to_string()))
    }
}

fn start(command: CommandBuilder, size: Size) -> Result<Program, String> {
    let explain = |error| format!("The shell does not start: {error}");
    let pair = native_pty_system()
        .openpty(in_cells(size))
        .map_err(explain)?;
    let reader = pair.master.try_clone_reader().map_err(explain)?;
    let writer = pair.master.take_writer().map_err(explain)?;
    let mut child = pair.slave.spawn_command(command).map_err(explain)?;
    // Only the shell may keep this end, or the output would go on without it.
    drop(pair.slave);

    let killer = child.clone_killer();
    let console = Console(Arc::new(Mutex::new(Some(pair.master))));
    let (send_output, output) = mpsc::channel(16);
    let (typed, receive_typed) = mpsc::channel(16);
    let (send_exit, exit) = watch::channel(None);
    let (is_running, gone) = channel::<()>();
    thread::spawn(move || read(reader, &send_output));
    thread::spawn(move || write(writer, receive_typed, &gone));
    let its_console = console.clone();
    thread::spawn(move || {
        let status = child.wait().ok();
        drop(is_running);
        // On Windows, this ends the output.
        its_console.close();
        let ended = status.filter(|status| status.signal().is_none());
        let code = ended.map(|status| status.exit_code());
        send_exit.send_replace(Some(Ended { code }));
    });
    Ok(Program {
        output,
        typed,
        console,
        shell: Shell { exit, killer },
    })
}

fn read(mut reader: Box<dyn Read + Send>, output: &mpsc::Sender<Vec<u8>>) {
    let mut buffer = vec![0; 64 * 1024];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return,
            // Go on when nobody listens any more. A shell only ends after
            // somebody has read its last words.
            Ok(count) => drop(output.blocking_send(buffer[..count].to_vec())),
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

fn write(
    mut writer: Box<dyn Write + Send>,
    mut typed: mpsc::Receiver<Vec<u8>>,
    gone: &Receiver<()>,
) {
    while let Some(data) = typed.blocking_recv() {
        if writer.write_all(&data).is_err() {
            break;
        }
    }
    // The writer says goodbye with Enter and Ctrl+D. In a shell that still
    // runs, that would start a command that is only half typed.
    let _ = gone.recv();
}

/// The terminal of the system, until the shell has ended.
#[derive(Clone)]
pub struct Console(Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>);

impl Console {
    pub fn resize(&self, size: Size) {
        let console = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(console) = &*console {
            // It only fails when the shell is about to end.
            let _ = console.resize(in_cells(size));
        }
    }

    fn close(&self) {
        let mut console = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *console = None;
    }
}

fn in_cells(size: Size) -> PtySize {
    let limit = |number: u32| number.clamp(1, i16::MAX as u32) as u16;
    PtySize {
        rows: limit(size.rows),
        cols: limit(size.columns),
        ..PtySize::default()
    }
}

struct Ended {
    /// Nothing when a signal has ended it.
    code: Option<u32>,
}

/// Dropping it closes the shell.
pub struct Shell {
    exit: watch::Receiver<Option<Ended>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

impl Shell {
    /// Waits for the end of the shell.
    pub async fn code(&self) -> Option<u32> {
        let mut exit = self.exit.clone();
        let ended = exit.wait_for(Option::is_some).await.ok()?;
        ended.as_ref()?.code
    }

    /// Waits until nothing more can come from it.
    pub async fn is_silent(&self) {
        self.code().await;
        sleep(LAST_WORDS).await;
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // The number of an ended shell can already belong to another program.
        if self.exit.borrow().is_none() {
            let _ = self.killer.kill();
        }
    }
}
