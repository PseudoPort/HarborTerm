//! Keeps one VPN connected for as long as the app runs.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime};

use harborterm_netstack::Stack;
use serde::Serialize;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::surroundings::{Change, Watcher};
use crate::{Connection, EndReason, Error, Line, Network};

/// While the tunnel is down, try again at least this often.
const TRY_AGAIN: Duration = Duration::from_secs(30);
const SIGN_OF_ACTIVITY: Duration = Duration::from_secs(30);
const STRANGER: &str = "the gateway shows a certificate that you have not accepted";
const LOG_LENGTH: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    /// Connect again after a drop. Without it, a drop ends the session.
    pub reconnect: bool,
    /// Send a little traffic, so that the gateway does not see an idle session.
    pub stay_active: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    #[default]
    Off,
    SigningIn,
    Connected,
    /// The tunnel is down and comes back by itself. Streams wait.
    Reconnecting,
    /// The gateway has ended the session.
    NeedsSignIn,
}

/// What a screen can show. Times are in seconds since 1970.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub state: State,
    /// It signs in again while the old session still works.
    pub renewing: bool,
    /// Why the last sign-in did not work, or why the session has ended.
    pub problem: Option<String>,
    /// What the gateway did, when the last sign-in did not work.
    pub steps: Vec<String>,
    pub session: Option<SessionReport>,
    pub log: Vec<Entry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionReport {
    pub since: u64,
    /// The gateway ends the session at this time.
    pub until: Option<u64>,
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub time: u64,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Event {
    SignedIn,
    /// The tunnel is back after a drop.
    Back {
        cause: Cause,
        seconds: u64,
        /// The connections through the VPN that stayed open.
        streams: usize,
    },
    /// The session has ended by itself.
    Ended {
        problem: String,
    },
    Disconnected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Cause {
    Sleep,
    Network,
    Unknown,
}

/// One VPN of the person. Dropping it disconnects.
pub struct Vpn {
    shared: Arc<Shared>,
}

struct Shared {
    report: watch::Sender<Report>,
    options: watch::Sender<Options>,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    session: Option<Session>,
    attempt: Option<Attempt>,
    /// Counts sign-ins and sessions, so that an old one does not speak for a
    /// new one.
    last: u64,
    /// The number of the newest session, also after it was switched off. An
    /// older one may still be signing off then.
    newest: u64,
    /// The person has switched it off. It then stays off until somebody asks.
    was_switched_off: bool,
}

struct Session {
    number: u64,
    stack: Stack,
    network: Arc<Network>,
    line: watch::Receiver<Line>,
    stop: oneshot::Sender<()>,
    task: JoinHandle<()>,
}

type Outcome = Option<Result<Stack, Arc<Error>>>;

struct Attempt {
    number: u64,
    /// Everybody who waits holds it. The sign-in stops when nobody does.
    outcome: Weak<watch::Receiver<Outcome>>,
    cancel: oneshot::Sender<()>,
}

impl Vpn {
    pub fn new(options: Options) -> Self {
        Self {
            shared: Arc::new(Shared {
                report: watch::Sender::default(),
                options: watch::Sender::new(options),
                inner: Mutex::default(),
            }),
        }
    }

    pub fn set_options(&self, options: Options) {
        self.shared.options.send_replace(options);
    }

    pub fn report(&self) -> watch::Receiver<Report> {
        self.shared.report.subscribe()
    }

    /// The network behind the VPN, also while the tunnel is down for a moment.
    pub fn stack(&self) -> Option<Stack> {
        let inner = self.shared.lock();
        inner.session.as_ref().map(|session| session.stack.clone())
    }

    /// What the gateway has said about it.
    pub fn network(&self) -> Option<Arc<Network>> {
        let inner = self.shared.lock();
        inner
            .session
            .as_ref()
            .map(|session| session.network.clone())
    }

    pub fn was_switched_off(&self) -> bool {
        self.shared.lock().was_switched_off
    }

    /// Signs in with `start`, unless the VPN is on. When somebody already signs
    /// in, this waits for the same result. The sign-in stops when everybody who
    /// waits for it is gone.
    ///
    /// Needs a tokio runtime.
    pub async fn connect<F>(&self, start: impl FnOnce() -> F) -> Result<Stack, Arc<Error>>
    where
        F: Future<Output = Result<Connection, Error>> + Send + 'static,
    {
        if let Some(stack) = self.stack() {
            return Ok(stack);
        }
        self.sign_in(start).await
    }

    /// Signs in although the VPN is on. The old session works until then.
    pub async fn renew<F>(&self, start: impl FnOnce() -> F) -> Result<Stack, Arc<Error>>
    where
        F: Future<Output = Result<Connection, Error>> + Send + 'static,
    {
        self.sign_in(start).await
    }

    async fn sign_in<F>(&self, start: impl FnOnce() -> F) -> Result<Stack, Arc<Error>>
    where
        F: Future<Output = Result<Connection, Error>> + Send + 'static,
    {
        let outcome = {
            let mut inner = self.shared.lock();
            let running = inner.attempt.as_ref();
            match running.and_then(|attempt| attempt.outcome.upgrade()) {
                Some(outcome) => outcome,
                None => {
                    let (sender, outcome) = watch::channel(None);
                    let outcome = Arc::new(outcome);
                    let (cancel, cancelled) = oneshot::channel();
                    inner.was_switched_off = false;
                    inner.last += 1;
                    let number = inner.last;
                    inner.attempt = Some(Attempt {
                        number,
                        outcome: Arc::downgrade(&outcome),
                        cancel,
                    });
                    let is_on = inner.session.is_some();
                    self.shared.report.send_modify(|report| {
                        report.problem = None;
                        report.steps.clear();
                        report.renewing = is_on;
                        if !is_on {
                            report.state = State::SigningIn;
                        }
                    });
                    let shared = self.shared.clone();
                    tokio::spawn(shared.attempt(number, start(), sender, cancelled));
                    outcome
                }
            }
        };
        let mut receiver = (*outcome).clone();
        let result = receiver.wait_for(Option::is_some).await;
        match result.as_deref() {
            Ok(Some(result)) => result.clone(),
            _ => Err(Arc::new(Error::Cancelled)),
        }
    }

    /// Stops a sign-in, or signs off at the gateway and waits for that.
    pub async fn disconnect(&self) {
        let session = {
            let mut inner = self.shared.lock();
            inner.was_switched_off = true;
            if let Some(attempt) = inner.attempt.take() {
                let _ = attempt.cancel.send(());
            }
            inner.session.take()
        };
        if let Some(session) = session {
            let _ = session.stop.send(());
            let _ = session.task.await;
        } else {
            // The person does not want to sign in again.
            self.shared.report.send_if_modified(|report| {
                let waited = report.state == State::NeedsSignIn;
                if waited {
                    report.state = State::Off;
                }
                waited
            });
        }
    }
}

impl Drop for Vpn {
    fn drop(&mut self) {
        let mut inner = self.shared.lock();
        // Both hear that their channel closes.
        inner.attempt = None;
        inner.session = None;
    }
}

enum End {
    Stopped,
    /// The person does not want it to come back after a drop.
    Dropped,
    ByItself(EndReason),
}

struct Outage {
    since: Instant,
    cause: Cause,
    last_try: Instant,
}

impl Outage {
    fn new(cause: Cause) -> Self {
        Self {
            since: Instant::now(),
            cause,
            last_try: Instant::now(),
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn attempt(
        self: Arc<Self>,
        number: u64,
        start: impl Future<Output = Result<Connection, Error>>,
        outcome: watch::Sender<Outcome>,
        cancelled: oneshot::Receiver<()>,
    ) {
        let result = tokio::select! {
            result = start => result,
            () = outcome.closed() => Err(Error::Cancelled),
            _ = cancelled => Err(Error::Cancelled),
        };
        let result = match result {
            Ok(connection) => Ok(self.begin(connection)),
            Err(error) => {
                self.give_up(number, &error);
                Err(Arc::new(error))
            }
        };
        outcome.send_replace(Some(result));
    }

    fn give_up(&self, number: u64, error: &Error) {
        let mut inner = self.lock();
        let newer = inner.attempt.take_if(|attempt| attempt.number != number);
        if newer.is_some() {
            inner.attempt = newer;
            return;
        }
        inner.attempt = None;
        let is_on = inner.session.is_some();
        // The old session still has the problem that the person looked at.
        let session = inner.session.as_ref();
        let is_suspicious = session.is_some_and(|old| *old.line.borrow() == Line::Suspicious);
        self.report.send_modify(|report| {
            report.renewing = false;
            if !is_on {
                report.state = State::Off;
            }
            report.problem = match error {
                Error::Cancelled => is_suspicious.then(|| STRANGER.into()),
                _ => Some(error.to_string()),
            };
            report.steps = match error {
                Error::SignIn { steps, .. } => steps.clone(),
                _ => Vec::new(),
            };
        });
    }

    fn begin(self: &Arc<Self>, connection: Connection) -> Stack {
        let stack = connection.stack().clone();
        let network = connection.network().clone();
        let report = SessionReport {
            since: seconds(SystemTime::now()),
            until: connection.until().map(seconds),
            addresses: network.addresses.iter().map(ToString::to_string).collect(),
        };
        let line = connection.line();
        let (stop, stopped) = oneshot::channel();
        let mut inner = self.lock();
        inner.attempt = None;
        inner.last += 1;
        let number = inner.last;
        inner.newest = number;
        let task = tokio::spawn(self.clone().keep(number, connection, stopped));
        // An older session ends when this drops its channel.
        inner.session = Some(Session {
            number,
            stack: stack.clone(),
            network: Arc::new(network),
            line,
            stop,
            task,
        });
        self.report.send_modify(|now| {
            now.state = State::Connected;
            now.renewing = false;
            now.problem = None;
            now.session = Some(report);
            note(now, Event::SignedIn);
        });
        stack
    }

    /// Runs next to a session until it ends.
    async fn keep(
        self: Arc<Self>,
        number: u64,
        mut connection: Connection,
        mut stopped: oneshot::Receiver<()>,
    ) {
        let mut line = connection.line();
        let mut watcher = Watcher::new();
        let mut looks = tokio::time::interval(Watcher::EVERY);
        looks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_activity = Instant::now();
        let mut cause = None;
        let mut outage: Option<Outage> = None;

        let end = loop {
            tokio::select! {
                _ = &mut stopped => break End::Stopped,
                reason = connection.ended() => break End::ByItself(reason),
                Ok(()) = line.changed() => {
                    let now = *line.borrow_and_update();
                    if now == Line::Suspicious {
                        self.tell(number, |report| report.problem = Some(STRANGER.into()));
                    }
                    if now == Line::Up {
                        cause = None;
                        if let Some(outage) = outage.take() {
                            let event = Event::Back {
                                cause: outage.cause,
                                seconds: outage.since.elapsed().as_secs(),
                                streams: connection.stack().open_streams(),
                            };
                            self.tell(number, |report| {
                                report.state = State::Connected;
                                report.problem = None;
                                note(report, event);
                            });
                        }
                    } else if !self.options.borrow().reconnect {
                        break End::Dropped;
                    } else if outage.is_none() {
                        outage = Some(Outage::new(cause.unwrap_or(Cause::Unknown)));
                        self.tell(number, |report| report.state = State::Reconnecting);
                    }
                }
                _ = looks.tick() => {
                    let now = Instant::now();
                    if let Some(change) = watcher.look() {
                        let new = match change {
                            Change::WokeUp => Cause::Sleep,
                            Change::Network => Cause::Network,
                        };
                        cause = Some(new);
                        // The time before the computer woke up does not count.
                        if outage.is_some() {
                            outage = Some(Outage::new(new));
                        }
                        connection.reconnect();
                    } else if let Some(outage) = &mut outage
                        && now - outage.last_try > TRY_AGAIN
                    {
                        outage.last_try = now;
                        connection.reconnect();
                    }
                    let is_due = now - last_activity > SIGN_OF_ACTIVITY;
                    if is_due && outage.is_none() && self.options.borrow().stay_active {
                        last_activity = now;
                        show_activity(&connection);
                    }
                }
            }
        };

        let (state, problem) = match end {
            End::Stopped | End::ByItself(EndReason::Disconnected) => (State::Off, None),
            End::Dropped => (State::Off, Some("the connection got lost")),
            End::ByItself(EndReason::SessionExpired) => {
                (State::NeedsSignIn, Some("the gateway wants a new sign-in"))
            }
            End::ByItself(EndReason::ClosedByGateway) => (
                State::NeedsSignIn,
                Some("the gateway has ended the session"),
            ),
            End::ByItself(EndReason::Lost) => (State::NeedsSignIn, Some("the connection got lost")),
        };
        connection.disconnect().await;
        let mut inner = self.lock();
        if inner.newest != number {
            return;
        }
        inner.session = None;
        let problem = problem.map(str::to_owned);
        self.report.send_modify(|report| {
            // Somebody may already sign in again.
            if inner.attempt.is_some() {
                report.renewing = false;
                report.state = State::SigningIn;
            } else {
                report.state = state;
                report.problem.clone_from(&problem);
            }
            report.session = None;
            note(
                report,
                match problem {
                    Some(problem) => Event::Ended { problem },
                    None => Event::Disconnected,
                },
            );
        });
    }

    /// Changes the report, unless the session is over.
    fn tell(&self, number: u64, change: impl FnOnce(&mut Report)) {
        let inner = self.lock();
        if inner
            .session
            .as_ref()
            .is_some_and(|session| session.number == number)
        {
            self.report.send_modify(change);
        }
    }
}

fn seconds(time: SystemTime) -> u64 {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

fn note(report: &mut Report, event: Event) {
    if report.log.len() == LOG_LENGTH {
        report.log.remove(0);
    }
    report.log.push(Entry {
        time: seconds(SystemTime::now()),
        event,
    });
}

/// Asks the name server inside the VPN for a name. Signs of life of the VPN
/// itself do not count as activity for a gateway.
fn show_activity(connection: &Connection) {
    let network = connection.network();
    let mut names = network.domain.iter().chain(&network.names);
    let name = names.next().map_or("localhost", String::as_str).to_owned();
    let stack = connection.stack().clone();
    tokio::spawn(async move {
        let _ = stack.resolve(&name).await;
    });
}
