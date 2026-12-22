//! Files and transfers against the small test server.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harborterm_core::{HostAddress, Way};
use harborterm_ssh::{
    Board, BoxFuture, Check, Conflict, Direct, Direction, Files, Form, HostKey, Kind, KnownHosts,
    Link, Order, Prompt, Queue, Secret, State, Target, Transfer,
};
use harborterm_test_ssh_server::{Cable, Rules, Shells, TestServer};
use tokio::sync::Notify;

/// Accepts the host, knows the password, and writes down every transfer.
#[derive(Default)]
struct Person {
    questions: Mutex<usize>,
    history: Mutex<Vec<Transfer>>,
    list: Mutex<Vec<Transfer>>,
    changed: Notify,
}

impl Prompt for Person {
    fn accept_host_key(&self, _: HostKey) -> BoxFuture<'_, bool> {
        Box::pin(async { true })
    }

    fn fill_in(&self, _: Form) -> BoxFuture<'_, Option<Vec<Secret>>> {
        *self.questions.lock().unwrap() += 1;
        Box::pin(async { Some(vec![Secret::new("right".into())]) })
    }
}

impl Board for Person {
    fn show(&self, transfer: &Transfer) {
        self.history.lock().unwrap().push(transfer.clone());
        let mut list = self.list.lock().unwrap();
        match list.iter_mut().find(|old| old.id == transfer.id) {
            Some(old) => *old = transfer.clone(),
            None => list.push(transfer.clone()),
        }
        self.changed.notify_one();
    }

    fn remove(&self, id: u32) {
        self.list.lock().unwrap().retain(|old| old.id != id);
        self.changed.notify_one();
    }
}

impl Person {
    async fn until(&self, id: u32, what: &str, is: impl Fn(&Transfer) -> bool) -> Transfer {
        let wait = async {
            loop {
                let list = self.list.lock().unwrap().clone();
                if let Some(transfer) = list.into_iter().find(|t| t.id == id && is(t)) {
                    return transfer;
                }
                self.changed.notified().await;
            }
        };
        match tokio::time::timeout(Duration::from_secs(30), wait).await {
            Ok(transfer) => transfer,
            Err(_) => panic!("no {what}: {:?}", self.list.lock().unwrap()),
        }
    }

    async fn done(&self, id: u32) -> Transfer {
        self.until(id, "end", |transfer| {
            matches!(
                transfer.state,
                State::Done { .. } | State::Skipped | State::Failed { .. } | State::Exists { .. }
            )
        })
        .await
    }

    fn has_resumed(&self) -> bool {
        let history = self.history.lock().unwrap();
        history
            .iter()
            .any(|transfer| transfer.state == State::Running { resumed: true })
    }
}

/// A computer and a host, each with a disk of its own.
struct World {
    folder: tempfile::TempDir,
    server: TestServer,
    person: Arc<Person>,
}

impl World {
    async fn new() -> Self {
        Self::with(Rules::default()).await
    }

    /// The folder `there` is the whole disk of the host, unless the rules name
    /// another one.
    async fn with(rules: Rules) -> Self {
        let folder = tempfile::tempdir().unwrap();
        fs::create_dir(folder.path().join("here")).unwrap();
        fs::create_dir(folder.path().join("there")).unwrap();
        let rules = Rules {
            password: Some("right".into()),
            files: rules.files.or(Some(folder.path().join("there"))),
            ..rules
        };
        let server = TestServer::start(0, rules).await.unwrap();
        Self {
            folder,
            server,
            person: Arc::default(),
        }
    }

    fn here(&self, path: &str) -> PathBuf {
        self.folder.path().join("here").join(path)
    }

    fn there(&self, path: &str) -> PathBuf {
        self.folder.path().join("there").join(path)
    }

    fn files(&self, port: u16) -> Arc<Files> {
        let target = Target {
            address: HostAddress::parse(&format!("tester@127.0.0.1:{port}")).unwrap(),
            command: None,
            // Now and then macOS loses the end of a connection. Then only this
            // shows that the cable is out.
            keep_alive: Duration::from_secs(2),
            way: Way::Automatic,
        };
        let known = KnownHosts::new(self.folder.path().join("known"), None);
        let link = Arc::new(Link::new(target, Arc::new(known), Arc::new(Direct)));
        Arc::new(Files::new(link, self.person.clone()))
    }

    fn queue(&self) -> Queue {
        self.queue_on(self.server.port())
    }

    fn queue_on(&self, port: u16) -> Queue {
        Queue::new(self.files(port), self.person.clone())
    }

    fn upload(&self, name: &str) -> Order {
        Order {
            direction: Direction::Upload,
            from_folder: self.here("").to_string_lossy().into_owned(),
            name: name.into(),
            to_folder: "/".into(),
        }
    }

    fn download(&self, name: &str) -> Order {
        Order {
            direction: Direction::Download,
            from_folder: "/".into(),
            name: name.into(),
            to_folder: self.here("").to_string_lossy().into_owned(),
        }
    }
}

/// Not a pattern that hides a block in the wrong place.
fn noise(size: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_u32;
    (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect()
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|item| item.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

const SAME: State = State::Done { check: Check::Same };

#[tokio::test]
async fn folders_can_be_seen_and_made() {
    let world = World::new().await;
    fs::create_dir_all(world.there("srv/Site")).unwrap();
    fs::write(world.there("srv/b.txt"), "12345").unwrap();
    fs::write(world.there("srv/A.txt"), "").unwrap();
    let files = world.files(world.server.port());

    let top = files.list("").await.unwrap();
    assert_eq!((top.path.as_str(), top.parent), ("/", None));
    files.create_folder("/srv", "new").await.unwrap();
    let folder = files.list("/srv/Site/..").await.unwrap();
    assert_eq!(folder.path, "/srv");
    assert_eq!(folder.parent.as_deref(), Some("/"));
    let seen: Vec<_> = folder.entries.iter().map(|e| (&*e.name, e.kind)).collect();
    let expected = [
        ("new", Kind::Folder),
        ("Site", Kind::Folder),
        ("A.txt", Kind::File),
        ("b.txt", Kind::File),
    ];
    assert_eq!(seen, expected);
    assert_eq!(folder.entries[3].size, 5);

    let problem = files.list("/gone").await.unwrap_err().to_string();
    assert_eq!(problem, "/gone: There is no such file or folder.");
    assert!(files.create_folder("/srv", "../up").await.is_err());
    assert_eq!(*world.person.questions.lock().unwrap(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_counts_as_what_it_leads_to() {
    use std::os::unix::fs::symlink;
    let world = World::new().await;
    fs::create_dir(world.there("folder")).unwrap();
    symlink("folder", world.there("to-folder")).unwrap();
    symlink("nowhere", world.there("to-nothing")).unwrap();
    let list = world.files(world.server.port()).list("/").await.unwrap();
    let kind = |name: &str| list.entries.iter().find(|e| e.name == name).unwrap().kind;
    assert_eq!(kind("to-folder"), Kind::Folder);
    assert_eq!(kind("to-nothing"), Kind::Other);
}

#[tokio::test]
async fn files_go_both_ways() {
    let world = World::new().await;
    let data = noise(3_000_001);
    fs::write(world.here("it's big.bin"), &data).unwrap();
    fs::write(world.here("empty"), "").unwrap();
    let queue = world.queue();

    let big = queue.add(world.upload("it's big.bin")).unwrap();
    let empty = queue.add(world.upload("empty")).unwrap();
    let shown = world.person.done(big).await;
    assert_eq!(
        (shown.state, shown.sent, shown.size),
        (SAME, 3_000_001, 3_000_001)
    );
    assert_eq!(world.person.done(empty).await.state, SAME);
    assert!(fs::read(world.there("it's big.bin")).unwrap() == data);
    // Nothing is left over.
    assert_eq!(names(&world.there("")), ["empty", "it's big.bin"]);

    fs::remove_file(world.here("it's big.bin")).unwrap();
    let back = queue.add(world.download("it's big.bin")).unwrap();
    assert_eq!(world.person.done(back).await.state, SAME);
    assert!(fs::read(world.here("it's big.bin")).unwrap() == data);
    assert_eq!(names(&world.here("")), ["empty", "it's big.bin"]);
    // One connection did it all.
    assert_eq!(world.server.sign_ins(), 1);
}

/// Pulls the cable when about a third has arrived.
async fn cut(world: &World, cable: &Cable, id: u32) {
    let person = &world.person;
    person.until(id, "progress", |t| t.sent > t.size / 3).await;
    cable.pull();
    let is_waiting = |t: &Transfer| matches!(t.state, State::Retrying { .. });
    let shown = person.until(id, "wait", is_waiting).await;
    assert!(shown.sent < shown.size, "the cable was too slow");
    cable.plug_in();
}

#[tokio::test]
async fn a_large_upload_survives_a_cut_connection() {
    let world = World::new().await;
    let data = noise(60_000_000);
    fs::write(world.here("large"), &data).unwrap();
    let cable = Cable::to(world.server.port()).await.unwrap();
    let queue = world.queue_on(cable.port());

    let id = queue.add(world.upload("large")).unwrap();
    cut(&world, &cable, id).await;
    assert!(!world.there("large").exists());
    assert_eq!(world.person.done(id).await.state, SAME);
    assert!(world.person.has_resumed());
    assert!(fs::read(world.there("large")).unwrap() == data);
    assert_eq!(names(&world.there("")), ["large"]);
    // The password is not asked again.
    assert_eq!(*world.person.questions.lock().unwrap(), 1);
}

#[tokio::test]
async fn a_large_download_survives_a_cut_connection() {
    let world = World::new().await;
    let data = noise(60_000_000);
    fs::write(world.there("large"), &data).unwrap();
    let cable = Cable::to(world.server.port()).await.unwrap();
    let queue = world.queue_on(cable.port());

    let id = queue.add(world.download("large")).unwrap();
    cut(&world, &cable, id).await;
    assert!(!world.here("large").exists());
    assert_eq!(world.person.done(id).await.state, SAME);
    assert!(world.person.has_resumed());
    assert!(fs::read(world.here("large")).unwrap() == data);
    assert_eq!(names(&world.here("")), ["large"]);
}

#[tokio::test]
async fn a_part_from_another_day_is_used_only_when_it_fits() {
    let world = World::new().await;
    let data = noise(2_000_000);
    let queue = world.queue();
    fs::write(world.here("good"), &data).unwrap();
    fs::write(world.there("good.harborterm-part"), &data[..900_000]).unwrap();
    let good = queue.add(world.upload("good")).unwrap();
    assert_eq!(world.person.done(good).await.state, SAME);
    assert!(world.person.has_resumed());
    assert!(fs::read(world.there("good")).unwrap() == data);

    // Another file with the same name.
    fs::write(world.there("bad"), &data).unwrap();
    fs::write(world.here("bad.harborterm-part"), vec![7; 900_000]).unwrap();
    let bad = queue.add(world.download("bad")).unwrap();
    assert_eq!(world.person.done(bad).await.state, SAME);
    assert!(fs::read(world.here("bad")).unwrap() == data);
}

#[tokio::test]
async fn a_host_without_checksums_gets_a_fresh_copy() {
    let world = World::with(Rules {
        no_checksums: true,
        ..Rules::default()
    })
    .await;
    fs::write(world.here("a"), "new text").unwrap();
    fs::write(world.there("a.harborterm-part"), "old").unwrap();
    let id = world.queue().add(world.upload("a"));
    // The queue is gone already, so nothing may have happened.
    assert!(id.is_ok());
    let queue = world.queue();
    let id = queue.add(world.upload("a")).unwrap();
    let state = world.person.done(id).await.state;
    assert_eq!(state, State::Done { check: Check::Size });
    assert_eq!(fs::read_to_string(world.there("a")).unwrap(), "new text");
}

#[tokio::test]
async fn nothing_is_replaced_without_a_question() {
    let world = World::new().await;
    for name in ["a", "b"] {
        fs::write(world.here(name), "new").unwrap();
        fs::write(world.there(name), "old").unwrap();
    }
    let queue = world.queue();
    let a = queue.add(world.upload("a")).unwrap();
    let b = queue.add(world.download("b")).unwrap();
    let asks = |name: &str| State::Exists { name: name.into() };
    assert_eq!(world.person.done(a).await.state, asks("a"));
    // A question does not hold up the others.
    assert_eq!(world.person.done(b).await.state, asks("b"));
    assert_eq!(fs::read_to_string(world.there("a")).unwrap(), "old");

    queue.answer(a, Conflict::Replace);
    queue.answer(b, Conflict::Skip);
    world.person.until(a, "copy", |t| t.state == SAME).await;
    let skipped = |t: &Transfer| t.state == State::Skipped;
    world.person.until(b, "skip", skipped).await;
    assert_eq!(fs::read_to_string(world.there("a")).unwrap(), "new");
    assert_eq!(fs::read_to_string(world.here("b")).unwrap(), "new");

    queue.clear_finished();
    assert!(world.person.list.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_folder_goes_with_everything_in_it() {
    let world = World::new().await;
    fs::create_dir_all(world.here("site/css/empty")).unwrap();
    fs::write(world.here("site/index.html"), "hello").unwrap();
    fs::write(world.here("site/css/app.css"), "body {}").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("..", world.here("site/loop")).unwrap();
    let left_out = usize::from(cfg!(unix));
    let queue = world.queue();

    let up = queue.add(world.upload("site")).unwrap();
    let shown = world.person.done(up).await;
    assert!(matches!(shown.state, State::Done { .. }), "{shown:?}");
    assert!(shown.is_folder);
    assert_eq!((shown.files, shown.size, shown.skipped), (2, 12, left_out));
    assert_eq!(names(&world.there("site")), ["css", "index.html"]);
    assert_eq!(names(&world.there("site/css")), ["app.css", "empty"]);

    fs::rename(world.there("site"), world.there("back")).unwrap();
    let down = queue.add(world.download("back")).unwrap();
    world.person.done(down).await;
    let text = fs::read_to_string(world.here("back/css/app.css")).unwrap();
    assert_eq!(text, "body {}");
    assert!(world.here("back/css/empty").is_dir());
}

#[tokio::test]
async fn pause_and_cancel() {
    let world = World::new().await;
    fs::write(world.here("large"), noise(60_000_000)).unwrap();
    fs::write(world.here("small"), "x").unwrap();
    let queue = world.queue();
    let large = queue.add(world.upload("large")).unwrap();
    let small = queue.add(world.upload("small")).unwrap();
    let person = &world.person;
    person.until(large, "progress", |t| t.sent > 0).await;
    queue.pause_all();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let paused = person
        .until(large, "pause", |t| t.state == State::Paused)
        .await;
    assert!(paused.sent < paused.size);
    assert!(!world.there("small").exists());

    queue.cancel(large);
    queue.resume_all();
    assert_eq!(person.done(small).await.state, SAME);
    assert_eq!(names(&world.there("")), ["small"]);
}

#[tokio::test]
async fn a_failed_one_does_not_stop_the_others() {
    let world = World::new().await;
    fs::write(world.here("good"), "x").unwrap();
    let queue = world.queue();
    let gone = queue.add(world.upload("gone")).unwrap();
    let good = queue.add(world.upload("good")).unwrap();
    assert_eq!(world.person.done(good).await.state, SAME);
    let shown = world.person.done(gone).await;
    assert!(matches!(shown.state, State::Failed { .. }), "{shown:?}");
    fs::write(world.here("gone"), "back").unwrap();
    queue.retry(gone);
    world.person.until(gone, "copy", |t| t.state == SAME).await;
}

#[cfg(unix)]
#[tokio::test]
async fn the_rights_of_a_file_stay() {
    use std::os::unix::fs::PermissionsExt;
    let rights = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let world = World::new().await;
    let set = |path: PathBuf, mode| {
        fs::write(&path, "x").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    };
    set(world.here("new.sh"), 0o755);
    set(world.here("old.conf"), 0o644);
    set(world.there("old.conf"), 0o600);
    let queue = world.queue();
    let new = queue.add(world.upload("new.sh")).unwrap();
    let old = queue.add(world.upload("old.conf")).unwrap();
    world.person.done(new).await;
    world.person.done(old).await;
    queue.answer(old, Conflict::Replace);
    world.person.until(old, "copy", |t| t.state == SAME).await;
    assert_eq!(rights(world.there("new.sh")), 0o755);
    // A secret file must not become open to everybody.
    assert_eq!(rights(world.there("old.conf")), 0o600);
}

#[tokio::test]
async fn a_host_with_one_shell_per_connection_still_gives_files() {
    let world = World::with(Rules {
        shells: Shells::OneAtATime,
        ..Rules::default()
    })
    .await;
    fs::write(world.here("a"), "x").unwrap();
    let queue = world.queue();
    let id = queue.add(world.upload("a")).unwrap();
    // No second channel is left for the checksum.
    let state = world.person.done(id).await.state;
    assert_eq!(state, State::Done { check: Check::Size });
}

/// The program that answers on most hosts. Every Mac has it.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn the_sftp_server_of_openssh() {
    let world = World::with(Rules {
        files: Some("/".into()),
        sftp_program: Some("/usr/libexec/sftp-server".into()),
        ..Rules::default()
    })
    .await;
    let data = noise(60_000_000);
    fs::write(world.here("large"), &data).unwrap();
    let there = fs::canonicalize(world.there("")).unwrap();
    let there = there.to_str().unwrap();
    let cable = Cable::to(world.server.port()).await.unwrap();
    let files = world.files(cable.port());
    let queue = Queue::new(files.clone(), world.person.clone());

    files.create_folder(there, "new").await.unwrap();
    let up = Order {
        to_folder: format!("{there}/new"),
        ..world.upload("large")
    };
    let id = queue.add(up.clone()).unwrap();
    cut(&world, &cable, id).await;
    assert_eq!(world.person.done(id).await.state, SAME);
    assert!(world.person.has_resumed());
    let folder = files.list(&format!("{there}/new")).await.unwrap();
    assert_eq!(folder.entries.len(), 1);
    assert_eq!(
        (&*folder.entries[0].name, folder.entries[0].size),
        ("large", 60_000_000)
    );

    // Replace it, and bring it back.
    fs::write(world.here("large"), "short").unwrap();
    let id = queue.add(up).unwrap();
    world.person.done(id).await;
    queue.answer(id, Conflict::Replace);
    world.person.until(id, "copy", |t| t.state == SAME).await;
    fs::remove_file(world.here("large")).unwrap();
    let down = Order {
        from_folder: format!("{there}/new"),
        ..world.download("large")
    };
    let id = queue.add(down).unwrap();
    assert_eq!(world.person.done(id).await.state, SAME);
    assert_eq!(fs::read_to_string(world.here("large")).unwrap(), "short");
}
