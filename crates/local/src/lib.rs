//! A shell on this computer. It has the same screen as a shell on a host, but
//! needs no connection and no sign-in.

mod program;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use harborterm_ssh::{Input, Screen, Size, Status};
use portable_pty::CommandBuilder;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, timeout_at};

use crate::program::Program;

/// The system hands out long output in tiny pieces, often line by line, and each
/// message to the screen costs time. So what comes this soon after another
/// message waits for more, up to the second number. A single key press never
/// waits.
const GATHER: Duration = Duration::from_millis(5);
const ENOUGH: usize = 64 * 1024;

/// A running terminal. Dropping it closes the shell.
pub struct LocalShell {
    input: mpsc::Sender<Input>,
    size: watch::Sender<Size>,
    /// Closes when this is dropped.
    _open: oneshot::Sender<()>,
}

impl LocalShell {
    /// Opens the shell of the person in their home folder. Needs a tokio
    /// runtime.
    pub fn open(screen: Arc<dyn Screen>, size: Size) -> Self {
        Self::start(command(), screen, size)
    }

    fn start(command: CommandBuilder, screen: Arc<dyn Screen>, size: Size) -> Self {
        let (input, receive_input) = mpsc::channel(64);
        let (size, receive_size) = watch::channel(size);
        let (open, closed) = oneshot::channel();
        let mut run = Run {
            command,
            screen,
            input: receive_input,
            size: receive_size,
        };
        tokio::spawn(async move {
            tokio::select! {
                () = run.run() => {}
                _ = closed => {}
            }
        });
        Self {
            input,
            size,
            _open: open,
        }
    }

    /// Outlives a lock on whatever holds the shell.
    pub fn input(&self) -> mpsc::Sender<Input> {
        self.input.clone()
    }

    pub fn resize(&self, size: Size) {
        self.size.send_replace(size);
    }
}

fn command() -> CommandBuilder {
    let mut command = if cfg!(windows) {
        let mut command = CommandBuilder::new("powershell.exe");
        command.arg("-NoLogo");
        command
    } else {
        // This is the login shell, which also reads the profile. An app that
        // somebody has opened with a click knows only the folders of the system.
        CommandBuilder::new_default_prog()
    };
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "HarborTerm");
    command.env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"));
    // Such an app has no language either. A Mac then takes every letter outside
    // of English for two or more.
    let names = ["LC_ALL", "LC_CTYPE", "LANG"];
    if cfg!(target_os = "macos") && names.iter().all(|name| command.get_env(name).is_none()) {
        command.env("LANG", "en_US.UTF-8");
    }
    command
}

struct Run {
    command: CommandBuilder,
    screen: Arc<dyn Screen>,
    input: mpsc::Receiver<Input>,
    size: watch::Receiver<Size>,
}

impl Run {
    async fn run(&mut self) {
        loop {
            self.screen.status(Status::Connecting);
            let size = *self.size.borrow_and_update();
            let status = match Program::start(self.command.clone(), size).await {
                Ok(program) => {
                    // Old key presses must not end up in a new shell.
                    while self.input.try_recv().is_ok() {}
                    self.screen.status(Status::Connected);
                    let code = self.carry(program).await;
                    Status::Ended { code, early: false }
                }
                Err(problem) => Status::Failed { problem },
            };
            self.screen.status(status);
            loop {
                match self.input.recv().await {
                    Some(Input::Reconnect) => break,
                    Some(Input::Data(_)) => {}
                    // The terminal is closing.
                    None => return,
                }
            }
        }
    }

    /// Both directions run side by side. Ctrl+C has to get in while a long
    /// output still comes out.
    async fn carry(&mut self, program: Program) -> Option<u32> {
        let Program {
            mut output,
            typed,
            console,
            shell,
        } = program;
        let screen = &self.screen;
        let show = async {
            let mut soon = Instant::now();
            loop {
                let next = tokio::select! {
                    biased;
                    data = output.recv() => data,
                    () = shell.is_silent() => None,
                };
                let Some(mut data) = next else { return };
                while data.len() < ENOUGH
                    && let Ok(Some(more)) = timeout_at(soon, output.recv()).await
                {
                    data.extend(more);
                }
                screen.output(data).await;
                soon = Instant::now() + GATHER;
            }
        };
        let (input, size) = (&mut self.input, &mut self.size);
        let write = async {
            loop {
                tokio::select! {
                    Some(input) = input.recv() => {
                        if let Input::Data(data) = input {
                            // It only fails when the shell has ended.
                            let _ = typed.send(data).await;
                        }
                    }
                    Ok(()) = size.changed() => console.resize(*size.borrow_and_update()),
                    // The terminal is closing.
                    else => return std::future::pending().await,
                }
            }
        };
        tokio::select! {
            () = show => {}
            () = write => {}
        }
        shell.code().await
    }
}
