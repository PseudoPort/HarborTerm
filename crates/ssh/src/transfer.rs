//! Copies files one after the other, and goes on where it stopped when the
//! connection got lost.
//!
//! A copy grows under a name of its own and gets the real one at the end, so a
//! half file never looks like a whole one.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use russh_sftp::client::fs::Metadata;
use russh_sftp::protocol::{FileType, OpenFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::fs;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use tokio::sync::{oneshot, watch};

use crate::files::{ON_THE_WAY, Session, check_name, join};
use crate::local::{changed, explain};
use crate::shell::WAITS;
use crate::{Cause, Error, Files};

/// Behind the name of a copy that is not complete.
const PART: &str = ".harborterm-part";
const BLOCK: usize = 256 * 1024;
/// Between two signs of progress on the screen.
const PACE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Direction {
    Upload,
    Download,
}

/// Copies one file, or one folder with everything in it.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub direction: Direction,
    pub from_folder: String,
    pub name: String,
    pub to_folder: String,
}

/// What to do with files that are already there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Conflict {
    Replace,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transfer {
    pub id: u32,
    pub direction: Direction,
    pub name: String,
    pub is_folder: bool,
    /// 0 until we have looked.
    pub files: usize,
    /// All files together.
    pub size: u64,
    pub sent: u64,
    /// Files that were already there, and what cannot be copied: links to
    /// folders, devices, and names that this system does not allow.
    pub skipped: usize,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum State {
    Waiting,
    Running {
        /// It did not have to start from the beginning.
        resumed: bool,
    },
    /// Both sides read the file again and compare the result.
    Checking,
    Paused,
    /// The connection got lost and comes back by itself.
    Retrying {
        seconds: u64,
        problem: String,
    },
    /// Needs [`Queue::answer`].
    Exists {
        name: String,
    },
    Done {
        check: Check,
    },
    /// The person did not want to replace the file.
    Skipped,
    /// Needs [`Queue::retry`].
    Failed {
        problem: String,
    },
}

/// For a folder, the last one that fits any of its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Check {
    /// Both sides have the same checksum.
    Same,
    /// The size is right. SSH protects the bytes on the way.
    Size,
    /// Something wrote to the original during the copy.
    Changed,
}

/// Where the transfers are shown. It must not call the queue back.
pub trait Board: Send + Sync + 'static {
    fn show(&self, transfer: &Transfer);
    fn remove(&self, id: u32);
}

/// The transfers of one host. Dropping it stops them, and what was copied so
/// far stays for the next time.
pub struct Queue {
    shared: Arc<Shared>,
    /// Closes when this is dropped.
    _open: oneshot::Sender<()>,
}

struct Shared {
    files: Arc<Files>,
    board: Arc<dyn Board>,
    jobs: Mutex<Jobs>,
    changed: watch::Sender<()>,
}

#[derive(Default)]
struct Jobs {
    last: u32,
    list: Vec<Job>,
    /// Transfers that nobody wants any more.
    cancelled: Vec<Work>,
}

struct Job {
    transfer: Transfer,
    /// Away while it is running.
    work: Option<Work>,
}

impl Queue {
    /// Needs a tokio runtime.
    pub fn new(files: Arc<Files>, board: Arc<dyn Board>) -> Self {
        let shared = Arc::new(Shared {
            files,
            board,
            jobs: Mutex::default(),
            changed: watch::Sender::new(()),
        });
        let (open, closed) = oneshot::channel();
        let worker = shared.clone();
        tokio::spawn(async move {
            tokio::select! {
                () = worker.work() => {}
                _ = closed => {}
            }
        });
        Self {
            shared,
            _open: open,
        }
    }

    pub fn add(&self, order: Order) -> Result<u32, Error> {
        check_name(&order.name)?;
        let (from, to) = match order.direction {
            Direction::Upload => (
                local_join(&order.from_folder, &order.name),
                join(&order.to_folder, &order.name),
            ),
            Direction::Download => (
                join(&order.from_folder, &order.name),
                local_join(&order.to_folder, &order.name),
            ),
        };
        let mut jobs = self.shared.lock();
        jobs.last += 1;
        let transfer = Transfer {
            id: jobs.last,
            direction: order.direction,
            name: order.name,
            is_folder: false,
            files: 0,
            size: 0,
            sent: 0,
            skipped: 0,
            state: State::Waiting,
        };
        self.shared.board.show(&transfer);
        let id = transfer.id;
        jobs.list.push(Job {
            transfer,
            work: Some(Work::new(order.direction, from, to)),
        });
        drop(jobs);
        self.shared.wake();
        Ok(id)
    }

    pub fn pause_all(&self) {
        self.shared.change(|job| {
            let can_pause = matches!(
                job.transfer.state,
                State::Waiting | State::Running { .. } | State::Checking | State::Retrying { .. }
            );
            can_pause.then_some(State::Paused)
        });
    }

    pub fn resume_all(&self) {
        self.shared
            .change(|job| (job.transfer.state == State::Paused).then_some(State::Waiting));
    }

    pub fn answer(&self, id: u32, conflict: Conflict) {
        self.shared.change(|job| {
            let waits = job.transfer.id == id && matches!(job.transfer.state, State::Exists { .. });
            let work = job.work.as_mut().filter(|_| waits)?;
            work.rule = Some(conflict);
            Some(State::Waiting)
        });
    }

    /// Tries a failed one again.
    pub fn retry(&self, id: u32) {
        self.shared.change(|job| {
            let failed =
                job.transfer.id == id && matches!(job.transfer.state, State::Failed { .. });
            let work = job.work.as_mut().filter(|_| failed)?;
            work.current = Current::default();
            Some(State::Waiting)
        });
    }

    /// Also removes the part that was copied so far.
    pub fn cancel(&self, id: u32) {
        self.shared.remove(|transfer| transfer.id == id);
    }

    pub fn clear_finished(&self) {
        self.shared
            .remove(|transfer| matches!(transfer.state, State::Done { .. } | State::Skipped));
    }
}

fn local_join(folder: &str, name: &str) -> String {
    Path::new(folder).join(name).to_string_lossy().into_owned()
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        self.changed.send_replace(());
    }

    fn change(&self, new_state: impl Fn(&mut Job) -> Option<State>) {
        for job in &mut self.lock().list {
            if let Some(state) = new_state(job) {
                job.transfer.state = state;
                self.board.show(&job.transfer);
            }
        }
        self.wake();
    }

    fn remove(&self, unwanted: impl Fn(&Transfer) -> bool) {
        let mut jobs = self.lock();
        let (gone, rest) = std::mem::take(&mut jobs.list)
            .into_iter()
            .partition(|job| unwanted(&job.transfer));
        jobs.list = rest;
        for job in gone {
            self.board.remove(job.transfer.id);
            jobs.cancelled.extend(job.work);
        }
        drop(jobs);
        self.wake();
    }

    fn update(&self, id: u32, change: impl FnOnce(&mut Transfer)) {
        let mut jobs = self.lock();
        if let Some(job) = jobs.list.iter_mut().find(|job| job.transfer.id == id)
            // The person was faster.
            && job.transfer.state != State::Paused
        {
            change(&mut job.transfer);
            self.board.show(&job.transfer);
        }
    }

    fn next(&self) -> Option<(u32, Work)> {
        let mut jobs = self.lock();
        let job = jobs
            .list
            .iter_mut()
            .find(|job| job.transfer.state == State::Waiting)?;
        Some((job.transfer.id, job.work.take()?))
    }

    async fn work(&self) {
        let mut changes = self.changed.subscribe();
        loop {
            changes.borrow_and_update();
            let cancelled = std::mem::take(&mut self.lock().cancelled);
            for work in cancelled {
                work.clean_up(&self.files).await;
            }
            let Some((id, mut work)) = self.next() else {
                if changes.changed().await.is_err() {
                    return;
                }
                continue;
            };
            let result = tokio::select! {
                result = self.carry(id, &mut work) => Some(result),
                () = self.is_unwanted(id) => None,
            };
            self.put_back(id, work, result);
        }
    }

    /// Returns when the person has paused or cancelled it.
    async fn is_unwanted(&self, id: u32) {
        let mut changes = self.changed.subscribe();
        loop {
            changes.borrow_and_update();
            let is_wanted = self
                .lock()
                .list
                .iter()
                .any(|job| job.transfer.id == id && job.transfer.state != State::Paused);
            if !is_wanted || changes.changed().await.is_err() {
                return;
            }
        }
    }

    fn put_back(&self, id: u32, work: Work, result: Option<Result<End, Error>>) {
        let mut jobs = self.lock();
        let Some(job) = jobs.list.iter_mut().find(|job| job.transfer.id == id) else {
            // A finished one has no part that is left over.
            if !matches!(result, Some(Ok(End::Done(_)))) {
                jobs.cancelled.push(work);
            }
            return;
        };
        let transfer = &mut job.transfer;
        match result {
            Some(Ok(End::Exists(name))) => transfer.state = State::Exists { name },
            Some(Ok(End::Done(_))) if !transfer.is_folder && transfer.skipped > 0 => {
                transfer.state = State::Skipped;
            }
            Some(Ok(End::Done(check))) => {
                transfer.sent = transfer.size;
                transfer.state = State::Done { check };
            }
            Some(Err(error)) => {
                transfer.state = State::Failed {
                    problem: error.to_string(),
                };
            }
            // It may already wait again, when the person was quick.
            None => {}
        }
        self.board.show(transfer);
        job.work = Some(work);
        drop(jobs);
        self.wake();
    }

    async fn carry(&self, id: u32, work: &mut Work) -> Result<End, Error> {
        let mut waits = WAITS.iter();
        loop {
            let before = work.safe();
            let result = async {
                let session = self.files.session(Cause::Retry).await?;
                let mut screen = Reporter {
                    shared: self,
                    id,
                    last: None,
                };
                work.run(&session, &mut screen).await
            };
            let problem = match result.await {
                Err(error) if !error.needs_person() => error.to_string(),
                result => return result,
            };
            if work.safe() > before {
                waits = WAITS.iter();
            }
            let seconds = *waits.next().unwrap_or(&WAITS[WAITS.len() - 1]);
            self.update(id, |transfer| {
                transfer.state = State::Retrying { seconds, problem };
            });
            tokio::time::sleep(Duration::from_secs(seconds)).await;
        }
    }
}

struct Reporter<'a> {
    shared: &'a Shared,
    id: u32,
    last: Option<Instant>,
}

impl Reporter<'_> {
    fn update(&mut self, change: impl FnOnce(&mut Transfer)) {
        self.shared.update(self.id, change);
    }

    /// Not every block, or the screen could not keep up.
    fn sent(&mut self, sent: u64) {
        if self.last.is_none_or(|last| last.elapsed() >= PACE) {
            self.last = Some(Instant::now());
            self.update(|transfer| transfer.sent = sent);
        }
    }
}

enum End {
    Done(Check),
    /// The person has to say what to do with this name.
    Exists(String),
}

struct Work {
    direction: Direction,
    from: String,
    to: String,
    rule: Option<Conflict>,
    plan: Option<Plan>,
    /// Of the files that are finished.
    sent: u64,
    check: Check,
    current: Current,
}

struct Plan {
    is_folder: bool,
    /// Every folder comes after the one that it is in.
    folders: VecDeque<String>,
    files: VecDeque<Item>,
    skipped: usize,
}

#[derive(Clone)]
struct Item {
    from: String,
    to: String,
    size: u64,
}

/// What we know about the file that is on its way.
#[derive(Default)]
struct Current {
    /// The version of the original that the part comes from.
    version: Option<Version>,
    /// So many bytes of it have arrived for sure.
    safe: u64,
    /// The part from an earlier time was not good.
    started_over: bool,
    /// Only the real name is missing.
    placing: Option<Check>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Version {
    size: u64,
    changed: Option<u64>,
}

impl From<&std::fs::Metadata> for Version {
    fn from(metadata: &std::fs::Metadata) -> Self {
        Self {
            size: metadata.len(),
            changed: changed(metadata),
        }
    }
}

impl From<&Metadata> for Version {
    fn from(metadata: &Metadata) -> Self {
        Self {
            size: metadata.len(),
            changed: metadata.mtime.map(u64::from),
        }
    }
}

enum Step {
    Done(Check),
    Skipped,
    Exists,
}

impl Work {
    fn new(direction: Direction, from: String, to: String) -> Self {
        Self {
            direction,
            from,
            to,
            rule: None,
            plan: None,
            sent: 0,
            check: Check::Same,
            current: Current::default(),
        }
    }

    fn safe(&self) -> u64 {
        self.sent + self.current.safe
    }

    async fn run(&mut self, session: &Session, screen: &mut Reporter<'_>) -> Result<End, Error> {
        screen.update(|transfer| transfer.state = State::Running { resumed: false });
        if self.plan.is_none() {
            let plan = match self.direction {
                Direction::Upload => plan_upload(&self.from, &self.to).await?,
                Direction::Download => plan_download(session, &self.from, &self.to).await?,
            };
            screen.update(|transfer| {
                transfer.is_folder = plan.is_folder;
                transfer.files = plan.files.len();
                transfer.size = plan.files.iter().map(|file| file.size).sum();
                transfer.skipped = plan.skipped;
            });
            self.plan = Some(plan);
        }
        while let Some(folder) = self.plan.as_ref().and_then(|plan| plan.folders.front()) {
            match self.direction {
                Direction::Upload => make_remote_folder(session, folder).await?,
                Direction::Download => {
                    explain(Path::new(folder), fs::create_dir_all(folder).await)?;
                }
            }
            self.plan.as_mut().map(|plan| plan.folders.pop_front());
        }
        while let Some(item) = self.plan.as_ref().and_then(|plan| plan.files.front()) {
            let item = item.clone();
            let step = match self.direction {
                Direction::Upload => self.upload(session, &item, screen).await?,
                Direction::Download => self.download(session, &item, screen).await?,
            };
            match step {
                Step::Exists => {
                    let name = item.to.rsplit(['/', std::path::MAIN_SEPARATOR]).next();
                    return Ok(End::Exists(name.unwrap_or(&item.to).to_owned()));
                }
                Step::Skipped => screen.update(|transfer| transfer.skipped += 1),
                Step::Done(check) => self.check = self.check.max(check),
            }
            self.current = Current::default();
            self.sent += item.size;
            let sent = self.sent;
            screen.sent(sent);
            self.plan.as_mut().map(|plan| plan.files.pop_front());
        }
        Ok(End::Done(self.check))
    }

    /// Says what to do when something already has the name of the copy.
    fn may_write(&self, is_there: bool, is_folder: bool, item: &Item) -> Result<(), Obstacle> {
        if is_folder {
            return Err(Obstacle::Error(in_the_way(&item.to)));
        }
        match self.rule {
            // The first try has already asked.
            _ if !is_there || self.current.version.is_some() => Ok(()),
            Some(Conflict::Replace) => Ok(()),
            Some(Conflict::Skip) => Err(Obstacle::Step(Step::Skipped)),
            None => Err(Obstacle::Step(Step::Exists)),
        }
    }

    /// Where to go on. The part can come from an earlier day and another
    /// original, so then only a checksum can say if it fits.
    async fn start_at(&mut self, session: &Session, version: Version, there: Option<u64>) -> u64 {
        let there = there.unwrap_or(0);
        let start = if self.current.version == Some(version) {
            there.min(self.current.safe)
        } else if self.current.version.is_none()
            && !self.current.started_over
            && (1..=version.size).contains(&there)
            && session.has_checksums().await
        {
            there
        } else {
            0
        };
        self.current.version = Some(version);
        self.current.safe = start;
        start
    }

    /// Compares the checksums. `None` means that it has to start over.
    fn judge(&mut self, item: &Item, ours: &str, theirs: &str, start: u64) -> Result<bool, Error> {
        if ours == theirs {
            return Ok(true);
        }
        let may_start_over = start > 0 && !self.current.started_over;
        self.current = Current {
            started_over: true,
            ..Current::default()
        };
        if may_start_over {
            Ok(false)
        } else {
            Err(Error::Different(item.from.clone()))
        }
    }

    /// SSH already protects the bytes on the way, so in a folder only the
    /// files with an interruption are worth the time.
    fn wants_checksum(&self, start: u64) -> bool {
        start > 0 || self.plan.as_ref().is_some_and(|plan| !plan.is_folder)
    }

    async fn upload(
        &mut self,
        session: &Session,
        item: &Item,
        screen: &mut Reporter<'_>,
    ) -> Result<Step, Error> {
        let source = Path::new(&item.from);
        let part = format!("{}{PART}", item.to);
        let old = session.metadata(&item.to).await?;
        let there = session.metadata(&part).await?;
        if let (Some(check), Some(old), None) = (self.current.placing, &old, &there)
            && Some(old.len()) == self.current.version.map(|version| version.size)
        {
            // Only the answer to our last request got lost.
            return Ok(Step::Done(check));
        }
        let is_folder = old.as_ref().is_some_and(Metadata::is_dir);
        match self.may_write(old.is_some(), is_folder, item) {
            Ok(()) => {}
            Err(Obstacle::Step(step)) => return Ok(step),
            Err(Obstacle::Error(error)) => return Err(error),
        }

        loop {
            let mut file = explain(source, fs::File::open(source).await)?;
            let metadata = explain(source, file.metadata().await)?;
            let version = Version::from(&metadata);
            let there = session.metadata(&part).await?.map(|part| part.len());
            let start = self.start_at(session, version, there).await;
            let mut hash = Sha256::new();
            explain(source, hash_first(&mut file, start, &mut hash).await)?;

            let flags = OpenFlags::WRITE | OpenFlags::CREATE;
            let flags = if start == 0 {
                flags | OpenFlags::TRUNCATE
            } else {
                flags
            };
            let copy = session
                .sftp
                .open_with_flags_and_attributes(part.as_str(), flags, rights_of(&metadata))
                .await;
            let mut copy = session.explain(&part, copy)?;
            session.explain_io(&part, copy.seek(SeekFrom::Start(start)).await)?;

            let before = self.sent;
            screen.update(|transfer| {
                transfer.state = State::Running { resumed: start > 0 };
                transfer.sent = before + start;
            });
            let mut sent = start;
            let mut block = vec![0; BLOCK];
            loop {
                let count = explain(source, file.read(&mut block).await)?;
                if count == 0 {
                    break;
                }
                hash.update(&block[..count]);
                session.explain_io(&part, copy.write_all(&block[..count]).await)?;
                sent += count as u64;
                self.current.safe = sent.saturating_sub(ON_THE_WAY).max(start);
                screen.sent(before + sent);
            }
            // This also waits until everything has arrived.
            session.explain_io(&part, copy.close().await)?;
            self.current.safe = sent;

            let after = explain(source, fs::metadata(source).await)?;
            let mut check = Check::Size;
            if Version::from(&after) != version || sent != version.size {
                check = Check::Changed;
            } else if self.wants_checksum(start) {
                screen.update(|transfer| {
                    transfer.state = State::Checking;
                    transfer.sent = before + sent;
                });
                if let Some(theirs) = session.checksum(&part).await? {
                    if !self.judge(item, &hex(hash), &theirs, start)? {
                        continue;
                    }
                    check = Check::Same;
                }
            }
            if check != Check::Same {
                let size = session.metadata(&part).await?.map(|part| part.len());
                if size != Some(sent) {
                    return Err(Error::Different(item.from.clone()));
                }
            }
            self.current.placing = Some(check);
            place_remote(session, &part, &item.to, old).await?;
            return Ok(Step::Done(check));
        }
    }

    async fn download(
        &mut self,
        session: &Session,
        item: &Item,
        screen: &mut Reporter<'_>,
    ) -> Result<Step, Error> {
        let target = Path::new(&item.to);
        let part_name = format!("{}{PART}", item.to);
        let part = Path::new(&part_name);
        let old = fs::metadata(target).await.ok();
        let is_folder = old.as_ref().is_some_and(std::fs::Metadata::is_dir);
        match self.may_write(old.is_some(), is_folder, item) {
            Ok(()) => {}
            Err(Obstacle::Step(step)) => return Ok(step),
            Err(Obstacle::Error(error)) => return Err(error),
        }

        loop {
            let source = session.sftp.open(item.from.as_str()).await;
            let mut source = session.explain(&item.from, source)?;
            let metadata = session.explain(&item.from, source.metadata().await)?;
            let version = Version::from(&metadata);
            let there = fs::metadata(part).await.ok().map(|part| part.len());
            let start = self.start_at(session, version, there).await;

            let mut options = fs::OpenOptions::new();
            options.read(true).write(true).create(true);
            options.truncate(start == 0);
            #[cfg(unix)]
            if let Some(rights) = metadata.permissions {
                // The person can always read and change the own copy.
                options.mode((rights & 0o777) | 0o600);
            }
            let mut copy = explain(part, options.open(part).await)?;
            let mut hash = Sha256::new();
            explain(part, hash_first(&mut copy, start, &mut hash).await)?;
            session.explain_io(&item.from, source.seek(SeekFrom::Start(start)).await)?;

            let before = self.sent;
            screen.update(|transfer| {
                transfer.state = State::Running { resumed: start > 0 };
                transfer.sent = before + start;
            });
            let mut sent = start;
            let mut block = vec![0; BLOCK];
            loop {
                let count = session.explain_io(&item.from, source.read(&mut block).await)?;
                if count == 0 {
                    break;
                }
                hash.update(&block[..count]);
                explain(part, copy.write_all(&block[..count]).await)?;
                sent += count as u64;
                self.current.safe = sent;
                screen.sent(before + sent);
            }
            explain(part, copy.flush().await)?;
            explain(part, copy.sync_all().await)?;
            drop(copy);

            let after = session.explain(&item.from, source.metadata().await)?;
            let mut check = Check::Size;
            if Version::from(&after) != version || sent != version.size {
                check = Check::Changed;
            } else if self.wants_checksum(start) {
                screen.update(|transfer| {
                    transfer.state = State::Checking;
                    transfer.sent = before + sent;
                });
                if let Some(theirs) = session.checksum(&item.from).await? {
                    if !self.judge(item, &hex(hash), &theirs, start)? {
                        continue;
                    }
                    check = Check::Same;
                }
            }
            let _ = source.close().await;
            explain(target, fs::rename(part, target).await)?;
            return Ok(Step::Done(check));
        }
    }

    /// Nobody waits for this, so problems do not count.
    async fn clean_up(self, files: &Files) {
        let Some(item) = self.plan.as_ref().and_then(|plan| plan.files.front()) else {
            return;
        };
        if self.current.version.is_none() && !self.current.started_over {
            return;
        }
        let part = format!("{}{PART}", item.to);
        match self.direction {
            Direction::Upload => {
                if let Some(session) = files.open_session().await {
                    let _ = session.sftp.remove_file(part).await;
                }
            }
            Direction::Download => {
                let _ = fs::remove_file(part).await;
            }
        }
    }
}

enum Obstacle {
    Step(Step),
    Error(Error),
}

fn in_the_way(path: &str) -> Error {
    Error::Path {
        path: path.to_owned(),
        reason: "A folder and a file have the same name.".into(),
    }
}

fn hex(hash: Sha256) -> String {
    use std::fmt::Write;
    hash.finalize()
        .iter()
        .fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}

/// Reads the bytes that are already on the other side.
async fn hash_first(file: &mut fs::File, count: u64, hash: &mut Sha256) -> std::io::Result<()> {
    let mut block = vec![0; BLOCK];
    let mut left = count;
    while left > 0 {
        let most = usize::try_from(left).unwrap_or(BLOCK).min(BLOCK);
        let count = file.read(&mut block[..most]).await?;
        if count == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        hash.update(&block[..count]);
        left -= count as u64;
    }
    Ok(())
}

/// A script that can run here can also run there.
fn rights_of(metadata: &std::fs::Metadata) -> Metadata {
    #[cfg(unix)]
    let permissions = {
        use std::os::unix::fs::PermissionsExt;
        Some((metadata.permissions().mode() & 0o777) | 0o600)
    };
    #[cfg(not(unix))]
    let permissions = {
        let _ = metadata;
        None
    };
    Metadata {
        permissions,
        ..Metadata::empty()
    }
}

async fn make_remote_folder(session: &Session, path: &str) -> Result<(), Error> {
    match session.metadata(path).await? {
        Some(metadata) if metadata.is_dir() => Ok(()),
        Some(_) => Err(in_the_way(path)),
        None => session.explain(path, session.sftp.create_dir(path).await),
    }
}

/// Gives the finished part its real name.
async fn place_remote(
    session: &Session,
    part: &str,
    to: &str,
    old: Option<Metadata>,
) -> Result<(), Error> {
    let Some(old) = old else {
        // This fails when somebody else has just made the same file.
        return session.explain(to, session.sftp.rename(part, to).await);
    };
    if let Some(rights) = old.permissions {
        let rights = Metadata {
            permissions: Some(rights & 0o7777),
            ..Metadata::empty()
        };
        // The file may belong to somebody else.
        let _ = session.sftp.set_metadata(part, rights).await;
    }
    if !session.explain(to, session.sftp.posix_rename(part, to).await)? {
        session.explain(to, session.sftp.remove_file(to).await)?;
        session.explain(to, session.sftp.rename(part, to).await)?;
    }
    Ok(())
}

async fn plan_upload(from: &str, to: &str) -> Result<Plan, Error> {
    let (from, to) = (from.to_owned(), to.to_owned());
    let look = tokio::task::spawn_blocking(move || {
        let mut plan = Plan::new();
        let root = Path::new(&from);
        let metadata = explain(root, std::fs::metadata(root))?;
        if metadata.is_file() {
            plan.files.push_back(Item {
                from,
                to,
                size: metadata.len(),
            });
            return Ok(plan);
        }
        if !metadata.is_dir() {
            return Err(not_a_file(&from));
        }
        plan.is_folder = true;
        let mut open = vec![(root.to_owned(), to)];
        while let Some((folder, to)) = open.pop() {
            for item in explain(&folder, std::fs::read_dir(&folder))? {
                let path = explain(&folder, item)?.path();
                let metadata = std::fs::metadata(&path).ok();
                let name = path.file_name().and_then(|name| name.to_str());
                let (Some(metadata), Some(name)) = (metadata, name) else {
                    plan.skipped += 1;
                    continue;
                };
                let to = join(&to, name);
                if metadata.is_file() {
                    plan.files.push_back(Item {
                        from: path.to_string_lossy().into_owned(),
                        to,
                        size: metadata.len(),
                    });
                } else if metadata.is_dir() && !path.is_symlink() {
                    open.push((path, to));
                } else {
                    plan.skipped += 1;
                }
            }
            plan.folders.push_back(to);
        }
        Ok(plan)
    });
    look.await.map_err(|_| Error::Cancelled)?
}

async fn plan_download(session: &Session, from: &str, to: &str) -> Result<Plan, Error> {
    let mut plan = Plan::new();
    let metadata = session.explain(from, session.sftp.metadata(from).await)?;
    if metadata.is_regular() {
        plan.files.push_back(Item {
            from: from.to_owned(),
            to: to.to_owned(),
            size: metadata.len(),
        });
        return Ok(plan);
    }
    if !metadata.is_dir() {
        return Err(not_a_file(from));
    }
    plan.is_folder = true;
    let mut open = vec![(from.to_owned(), to.to_owned())];
    while let Some((folder, to)) = open.pop() {
        let items = session.explain(&folder, session.sftp.read_dir(folder.as_str()).await)?;
        for item in items {
            let (name, mut metadata) = (item.file_name(), item.metadata());
            if check_name(&name).is_err() {
                plan.skipped += 1;
                continue;
            }
            let (from, to) = (join(&folder, &name), local_join(&to, &name));
            let is_link = metadata.file_type() == FileType::Symlink;
            if is_link && let Some(target) = session.metadata(&from).await.ok().flatten() {
                metadata = target;
            }
            if metadata.is_regular() {
                plan.files.push_back(Item {
                    from,
                    to,
                    size: metadata.len(),
                });
            } else if metadata.is_dir() && !is_link {
                open.push((from, to));
            } else {
                plan.skipped += 1;
            }
        }
        plan.folders.push_back(to);
    }
    Ok(plan)
}

impl Plan {
    fn new() -> Self {
        Self {
            is_folder: false,
            folders: VecDeque::new(),
            files: VecDeque::new(),
            skipped: 0,
        }
    }
}

fn not_a_file(path: &str) -> Error {
    Error::Path {
        path: path.to_owned(),
        reason: "This is not a file or a folder.".into(),
    }
}
