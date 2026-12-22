use std::sync::Arc;
use std::time::Duration;

use russh::client::Msg;
use russh::{ChannelMsg, ChannelWriteHalf};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};

use crate::link::Connection;
use crate::{BoxFuture, Cause, Error, Link, Prompt};

/// Seconds before each new try after a lost connection. The last one repeats.
pub(crate) const WAITS: [u64; 6] = [1, 2, 4, 8, 15, 30];

/// One terminal on the screen.
pub trait Screen: Prompt {
    fn status(&self, status: Status);

    /// Shows bytes from the host. It may take its time, and the host then waits.
    fn output(&self, data: Vec<u8>) -> BoxFuture<'_, ()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Status {
    Connecting,
    Connected,
    /// The connection got lost and comes back by itself.
    Waiting {
        seconds: u64,
        problem: String,
    },
    /// The shell has ended. [`Input::Reconnect`] opens a new one.
    Ended {
        code: Option<u32>,
        /// The host did this by itself, before the person typed anything.
        early: bool,
    },
    /// It needs the person. [`Input::Reconnect`] tries again.
    Failed {
        problem: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Size {
    pub columns: u32,
    pub rows: u32,
}

#[derive(Debug)]
pub enum Input {
    Data(Vec<u8>),
    Reconnect,
}

/// A running terminal. Dropping it closes the shell.
pub struct Shell {
    link: Arc<Link>,
    input: mpsc::Sender<Input>,
    size: watch::Sender<Size>,
    /// Closes when this is dropped.
    _open: oneshot::Sender<()>,
}

impl Shell {
    /// Needs a tokio runtime.
    pub fn open(link: Arc<Link>, screen: Arc<dyn Screen>, size: Size) -> Self {
        let (input, receive_input) = mpsc::channel(64);
        let (size, receive_size) = watch::channel(size);
        let (open, closed) = oneshot::channel();
        let mut run = Run {
            link: link.clone(),
            screen,
            input: receive_input,
            size: receive_size,
            connection: None,
            is_first: true,
            cause: Cause::Person,
            typed: false,
            to_host: None,
        };
        tokio::spawn(async move {
            tokio::select! {
                () = run.run() => {}
                _ = closed => {}
            }
            // Others may still use the connection, so end only this shell.
            if let Some(to_host) = run.to_host {
                let _ = to_host.close().await;
            }
        });
        Self {
            link,
            input,
            size,
            _open: open,
        }
    }

    /// For another shell on the same host, without a new sign-in.
    pub fn link(&self) -> &Arc<Link> {
        &self.link
    }

    /// Outlives a lock on whatever holds the shell.
    pub fn input(&self) -> mpsc::Sender<Input> {
        self.input.clone()
    }

    pub fn resize(&self, size: Size) {
        self.size.send_replace(size);
    }
}

struct Run {
    link: Arc<Link>,
    screen: Arc<dyn Screen>,
    input: mpsc::Receiver<Input>,
    size: watch::Receiver<Size>,
    /// Only while the shell runs. The last shell to let go closes it.
    connection: Option<Arc<Connection>>,
    /// No other shell came before this one on its connection.
    is_first: bool,
    cause: Cause,
    typed: bool,
    to_host: Option<ChannelWriteHalf<Msg>>,
}

enum End {
    /// The shell on the host is finished.
    Ended(Option<u32>),
    Lost,
}

impl Run {
    async fn run(&mut self) {
        let mut waits = WAITS.iter();
        let mut was_connected = false;
        loop {
            self.screen.status(Status::Connecting);
            let problem = match self.start().await {
                Ok(channel) => {
                    waits = WAITS.iter();
                    was_connected = true;
                    // Old key presses must not end up in a new shell.
                    while self.input.try_recv().is_ok() {}
                    self.screen.status(Status::Connected);
                    let end = self.carry(channel).await;
                    self.let_go();
                    let refused = match &end {
                        Ok(End::Lost) => false,
                        Ok(End::Ended(code)) => {
                            let is_shell = self.link.target().command.is_none();
                            is_shell && !self.typed && *code != Some(0)
                        }
                        Err(_) => true,
                    };
                    // For some gateways a sign-in counts for one shell only, or
                    // only for a while.
                    if refused && !self.is_first {
                        self.link = Arc::new(self.link.separate().await);
                        continue;
                    }
                    match end {
                        Ok(End::Lost) => "The connection got lost.".to_owned(),
                        Ok(End::Ended(code)) => {
                            let early = refused;
                            self.screen.status(Status::Ended { code, early });
                            self.cause = self.wait(None).await;
                            was_connected = false;
                            continue;
                        }
                        Err(error) => {
                            was_connected = false;
                            error.to_string()
                        }
                    }
                }
                Err(error) => {
                    self.let_go();
                    was_connected &= !error.needs_person();
                    error.to_string()
                }
            };
            let delay = if was_connected {
                let seconds = *waits.next().unwrap_or(&WAITS[WAITS.len() - 1]);
                self.screen.status(Status::Waiting { seconds, problem });
                Some(Duration::from_secs(seconds))
            } else {
                self.screen.status(Status::Failed { problem });
                None
            };
            self.cause = self.wait(delay).await;
        }
    }

    fn let_go(&mut self) {
        self.to_host = None;
        self.connection = None;
    }

    /// Until the time is over, or the person does not want to wait.
    async fn wait(&mut self, delay: Option<Duration>) -> Cause {
        let timer = async {
            match delay {
                Some(delay) => tokio::time::sleep(delay).await,
                None => std::future::pending().await,
            }
        };
        tokio::pin!(timer);
        loop {
            tokio::select! {
                () = &mut timer => return Cause::Retry,
                Some(input) = self.input.recv() => {
                    if let Input::Reconnect = input {
                        return Cause::Person;
                    }
                }
            }
        }
    }

    async fn connect(&mut self) -> Result<Arc<Connection>, Error> {
        let connection = self
            .link
            .connection(self.screen.clone(), self.cause)
            .await?;
        self.is_first = connection.is_first_shell();
        Ok(self.connection.insert(connection).clone())
    }

    async fn start(&mut self) -> Result<russh::Channel<Msg>, Error> {
        self.typed = false;
        let channel = match self.connect().await?.open_session().await {
            // Another shell may already use the only place on this connection.
            Err(russh::Error::ChannelOpenFailure(_)) if !self.is_first => {
                self.link = Arc::new(self.link.separate().await);
                self.connect().await?.open_session().await?
            }
            channel => channel?,
        };
        let Size { columns, rows } = *self.size.borrow_and_update();
        channel
            .request_pty(false, "xterm-256color", columns, rows, 0, 0, &[])
            .await?;
        match &self.link.target().command {
            Some(command) => channel.exec(true, command.as_str()).await?,
            None => channel.request_shell(true).await?,
        }
        Ok(channel)
    }

    /// Both directions run side by side. Ctrl+C has to get out while a long
    /// output still comes in.
    async fn carry(&mut self, channel: russh::Channel<Msg>) -> Result<End, Error> {
        let (mut from_host, to_host) = channel.split();
        let to_host = &*self.to_host.insert(to_host);
        let screen = &self.screen;
        let read = async {
            let mut code = None;
            loop {
                match from_host.wait().await {
                    Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                        screen.output(data.to_vec()).await;
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(Some(exit_status)),
                    Some(ChannelMsg::ExitSignal { .. }) => code = Some(None),
                    Some(ChannelMsg::Failure) => return Err(Error::NoShell),
                    Some(ChannelMsg::Close) => return Ok(End::Ended(code.flatten())),
                    None => return Ok(code.map_or(End::Lost, End::Ended)),
                    Some(_) => {}
                }
            }
        };
        let (input, size, typed) = (&mut self.input, &mut self.size, &mut self.typed);
        let write = async {
            loop {
                let sent = tokio::select! {
                    Some(input) = input.recv() => match input {
                        Input::Data(data) => {
                            *typed = true;
                            to_host.data_bytes(data).await
                        }
                        Input::Reconnect => Ok(()),
                    },
                    Ok(()) = size.changed() => {
                        let Size { columns, rows } = *size.borrow_and_update();
                        to_host.window_change(columns, rows, 0, 0).await
                    }
                    // The terminal is closing.
                    else => return std::future::pending().await,
                };
                if sent.is_err() {
                    // The other direction may still hold the last words.
                    return std::future::pending().await;
                }
            }
        };
        tokio::select! {
            end = read => end,
            end = write => end,
        }
    }
}
