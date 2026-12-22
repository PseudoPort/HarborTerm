//! Whole connections against the small test server.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use harborterm_core::{HostAddress, Way};
use harborterm_ssh::{
    BoxFuture, Direct, Form, HostKey, Input, KnownHosts, Link, Prompt, Screen, Secret, SecretId,
    Shell, Size, Status, Target,
};
use harborterm_test_ssh_server::{Cable, Rules, Shells, TestServer};
use russh::keys::ssh_key::LineEnding;
use russh::keys::{Algorithm, PrivateKey};
use tokio::sync::Notify;

const SIZE: Size = Size {
    columns: 80,
    rows: 24,
};

/// A screen that writes everything down and answers from a list.
#[derive(Default)]
struct Fake {
    log: Mutex<Log>,
    changed: Notify,
}

#[derive(Default)]
struct Log {
    text: String,
    statuses: Vec<Status>,
    host_keys: Vec<HostKey>,
    forms: Vec<Form>,
    answers: VecDeque<&'static str>,
    refuse_host_key: bool,
}

impl Prompt for Fake {
    fn accept_host_key(&self, key: HostKey) -> BoxFuture<'_, bool> {
        let mut log = self.log.lock().unwrap();
        log.host_keys.push(key);
        let accept = !log.refuse_host_key;
        Box::pin(async move { accept })
    }

    fn fill_in(&self, form: Form) -> BoxFuture<'_, Option<Vec<Secret>>> {
        let mut log = self.log.lock().unwrap();
        let answers = form
            .fields
            .iter()
            .map(|_| log.answers.pop_front().map(|text| Secret::new(text.into())))
            .collect();
        log.forms.push(form);
        Box::pin(async move { answers })
    }
}

impl Screen for Fake {
    fn status(&self, status: Status) {
        self.log.lock().unwrap().statuses.push(status);
        self.changed.notify_one();
    }

    fn output(&self, data: Vec<u8>) -> BoxFuture<'_, ()> {
        let text = String::from_utf8_lossy(&data).into_owned();
        self.log.lock().unwrap().text.push_str(&text);
        self.changed.notify_one();
        Box::pin(async {})
    }
}

impl Fake {
    fn new(answers: &[&'static str]) -> Arc<Self> {
        let screen = Self::default();
        screen.log.lock().unwrap().answers = answers.iter().copied().collect();
        Arc::new(screen)
    }

    async fn until(&self, what: &str, done: impl Fn(&Log) -> bool) {
        let wait = async {
            while !done(&self.log.lock().unwrap()) {
                self.changed.notified().await;
            }
        };
        if tokio::time::timeout(Duration::from_secs(15), wait)
            .await
            .is_err()
        {
            let log = self.log.lock().unwrap();
            panic!("no {what}. {:?}\n{}", log.statuses, log.text);
        }
    }

    async fn sees(&self, text: &str) {
        self.until(text, |log| log.text.contains(text)).await;
    }

    async fn is(&self, status: Status) {
        let name = format!("{status:?}");
        self.until(&name, |log| log.statuses.last() == Some(&status))
            .await;
    }

    async fn fails(&self) -> String {
        self.until("failure", |log| {
            matches!(log.statuses.last(), Some(Status::Failed { .. }))
        })
        .await;
        match self.log.lock().unwrap().statuses.last() {
            Some(Status::Failed { problem }) => problem.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn questions(&self) -> Vec<(String, bool)> {
        let log = self.log.lock().unwrap();
        log.forms
            .iter()
            .map(|form| (form.fields[0].label.clone(), form.problem.is_some()))
            .collect()
    }
}

struct Home {
    folder: tempfile::TempDir,
}

impl Home {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn known_hosts(&self) -> Arc<KnownHosts> {
        Arc::new(KnownHosts::new(self.folder.path().join("known"), None))
    }

    fn link(&self, address: &str) -> Arc<Link> {
        self.link_with(address, None)
    }

    fn link_with(&self, address: &str, command: Option<&str>) -> Arc<Link> {
        let target = Target {
            address: HostAddress::parse(address).unwrap(),
            command: command.map(str::to_owned),
            keep_alive: Duration::from_secs(30),
            way: Way::Automatic,
        };
        Arc::new(Link::new(target, self.known_hosts(), Arc::new(Direct)))
    }

    /// Writes a new key to a file.
    fn key(&self, passphrase: Option<&str>) -> (String, PrivateKey) {
        let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
        let saved = match passphrase {
            Some(passphrase) => key.encrypt(&mut rand::rng(), passphrase).unwrap(),
            None => key.clone(),
        };
        let path = self.folder.path().join("id_test");
        saved.write_openssh_file(&path, LineEnding::LF).unwrap();
        (path.to_string_lossy().into_owned(), key)
    }
}

fn with_password() -> Rules {
    Rules {
        password: Some("right".into()),
        ..Rules::default()
    }
}

fn ended(code: u32) -> Status {
    Status::Ended {
        code: Some(code),
        early: false,
    }
}

async fn type_in(shell: &Shell, text: &str) {
    let input = shell.input();
    input.send(Input::Data(text.into())).await.unwrap();
}

#[tokio::test]
async fn a_terminal_works_from_start_to_end() {
    let server = TestServer::start(0, with_password()).await.unwrap();
    let home = Home::new();
    let screen = Fake::new(&["right"]);
    let address = format!("tester@127.0.0.1:{}", server.port());
    let shell = Shell::open(home.link(&address), screen.clone(), SIZE);

    screen.sees("Welcome").await;
    type_in(&shell, "size\r").await;
    screen.sees("80 x 24").await;
    shell.resize(Size {
        columns: 120,
        rows: 40,
    });
    // The new size and the next command take different ways out.
    tokio::time::sleep(Duration::from_millis(100)).await;
    type_in(&shell, "size\r").await;
    screen.sees("120 x 40").await;
    type_in(&shell, "count 20000\r").await;
    screen.sees("line 20000\r\n").await;
    type_in(&shell, "exit 3\r").await;
    screen.is(ended(3)).await;

    let input = shell.input();
    input.send(Input::Reconnect).await.unwrap();
    screen.is(Status::Connected).await;

    let log = screen.log.lock().unwrap();
    assert_eq!(log.host_keys.len(), 1);
    assert_eq!(log.host_keys[0].fingerprint, server.fingerprint());
    assert!(log.host_keys[0].known.is_empty());
    assert_eq!(log.forms.len(), 1, "one question for the password");
    assert_eq!(
        log.forms[0].secret,
        Some(SecretId::Password {
            user: "tester".into(),
            host: "127.0.0.1".into(),
            port: server.port(),
        })
    );
}

#[tokio::test]
async fn a_wrong_password_is_asked_again_and_then_given_up() {
    let server = TestServer::start(0, with_password()).await.unwrap();
    let home = Home::new();
    let address = format!("tester@127.0.0.1:{}", server.port());

    let screen = Fake::new(&["wrong", "right"]);
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    let password = |again| ("Password".to_owned(), again);
    assert_eq!(screen.questions(), [password(false), password(true)]);

    let screen = Fake::new(&["a", "b", "c", "right"]);
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    assert!(screen.fails().await.contains("did not accept"));
    assert_eq!(screen.questions().len(), 3);

    // Closing the question stops at once.
    let screen = Fake::new(&[]);
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    assert!(screen.fails().await.contains("cancelled"));
    assert_eq!(server.sign_ins(), 1);
}

#[tokio::test]
async fn a_missing_user_name_is_asked() {
    let server = TestServer::start(0, with_password()).await.unwrap();
    let home = Home::new();
    let screen = Fake::new(&["tester", "right"]);
    let address = format!("127.0.0.1:{}", server.port());
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    assert_eq!(screen.questions()[0].0, "User name");
}

#[tokio::test]
async fn a_key_file_signs_in_without_a_question() {
    let home = Home::new();
    let (path, key) = home.key(None);
    let rules = Rules {
        key: Some(key.public_key().clone()),
        ..with_password()
    };
    let server = TestServer::start(0, rules).await.unwrap();
    let screen = Fake::new(&[]);
    let address = format!("ssh -i \"{path}\" -p {} tester@127.0.0.1", server.port());
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    assert!(screen.questions().is_empty());
}

#[tokio::test]
async fn a_locked_key_asks_for_its_passphrase() {
    let home = Home::new();
    let (path, key) = home.key(Some("open"));
    let address = |port| format!("ssh -i \"{path}\" -p {port} tester@127.0.0.1");
    let rules = Rules {
        key: Some(key.public_key().clone()),
        ..with_password()
    };
    let server = TestServer::start(0, rules).await.unwrap();
    let screen = Fake::new(&["wrong", "open"]);
    let _shell = Shell::open(home.link(&address(server.port())), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    assert_eq!(screen.questions().len(), 2);
    assert!(screen.questions()[1].1);

    // A host that does not want the key must not cause the question.
    let server = TestServer::start(0, with_password()).await.unwrap();
    let screen = Fake::new(&["right"]);
    let _shell = Shell::open(home.link(&address(server.port())), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    assert_eq!(screen.questions(), [("Password".to_owned(), false)]);
}

#[tokio::test]
async fn a_code_is_asked_after_the_password() {
    let rules = Rules {
        code: Some("123456".into()),
        ..with_password()
    };
    let server = TestServer::start(0, rules).await.unwrap();
    let home = Home::new();
    let screen = Fake::new(&["right", "123456"]);
    let address = format!("tester@127.0.0.1:{}", server.port());
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    let log = screen.log.lock().unwrap();
    assert_eq!(log.forms[0].message.as_deref(), Some("Test host"));
    assert_eq!(log.forms[1].fields[0].label, "Verification code");
    assert_eq!(log.forms[1].secret, None, "a code works only once");
}

#[tokio::test]
async fn a_lost_connection_comes_back_without_a_question() {
    let server = TestServer::start(0, with_password()).await.unwrap();
    let cable = Cable::to(server.port()).await.unwrap();
    let home = Home::new();
    let screen = Fake::new(&["right"]);
    let address = format!("tester@127.0.0.1:{}", cable.port());
    let shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;

    cable.pull();
    screen
        .until("second wait", |log| {
            matches!(
                log.statuses.last(),
                Some(Status::Waiting { seconds: 2, .. })
            )
        })
        .await;
    // Typed into nothing, so it must not run later.
    type_in(&shell, "exit 9\r").await;
    cable.plug_in();
    shell.input().send(Input::Reconnect).await.unwrap();
    screen.is(Status::Connected).await;
    type_in(&shell, "size\r").await;
    screen.sees("80 x 24").await;
    assert_eq!(screen.questions().len(), 1);
    assert_eq!(server.sign_ins(), 2);
}

#[tokio::test]
async fn a_changed_host_key_stops_the_connection() {
    let first = TestServer::start(0, with_password()).await.unwrap();
    let port = first.port();
    let home = Home::new();
    let address = format!("tester@127.0.0.1:{port}");
    let screen = Fake::new(&["right"]);
    let shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    let old = first.fingerprint();
    drop((shell, first));

    let mut second = TestServer::start(port, with_password()).await;
    while second.is_err() {
        tokio::time::sleep(Duration::from_millis(50)).await;
        second = TestServer::start(port, with_password()).await;
    }
    let second = second.unwrap();
    let screen = Fake::new(&["right"]);
    screen.log.lock().unwrap().refuse_host_key = true;
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    assert!(screen.fails().await.contains("host key"));
    assert_eq!(screen.log.lock().unwrap().host_keys[0].known, [old]);
    assert!(screen.questions().is_empty(), "no password for a stranger");
    assert_eq!(second.sign_ins(), 0);

    // The person can say that the new key is right.
    let screen = Fake::new(&["right"]);
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    let screen = Fake::new(&["right"]);
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    assert!(screen.log.lock().unwrap().host_keys.is_empty());
}

#[tokio::test]
async fn shells_on_one_link_share_the_sign_in() {
    let server = TestServer::start(0, with_password()).await.unwrap();
    let home = Home::new();
    let address = format!("tester@127.0.0.1:{}", server.port());
    let screens = [Fake::new(&["right"]), Fake::new(&["right"])];
    let link = home.link(&address);
    let shells = screens
        .each_ref()
        .map(|screen| Shell::open(link.clone(), screen.clone(), SIZE));
    for screen in &screens {
        screen.is(Status::Connected).await;
    }
    let asked: usize = screens.iter().map(|screen| screen.questions().len()).sum();
    assert_eq!((asked, server.sign_ins()), (1, 1));

    // Closing one leaves the other alone, and leaves nothing on the host.
    assert_eq!(server.shells(), 2);
    let [one, two] = shells;
    drop(one);
    shells_left(&server, 1).await;
    type_in(&two, "hostname\r").await;
    screens[1].sees("internal-test-host").await;
    drop((two, link));
    shells_left(&server, 0).await;
}

async fn shells_left(server: &TestServer, count: usize) {
    for _ in 0..100 {
        if server.shells() == count {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{} shells are still open", server.shells());
}

#[tokio::test]
async fn a_host_with_one_shell_per_connection_gets_more_connections() {
    let rules = Rules {
        shells: Shells::OneAtATime,
        ..with_password()
    };
    let server = TestServer::start(0, rules).await.unwrap();
    let home = Home::new();
    let address = format!("tester@127.0.0.1:{}", server.port());
    let link = home.link(&address);
    let first = Fake::new(&["right"]);
    let _first_shell = Shell::open(link.clone(), first.clone(), SIZE);
    first.is(Status::Connected).await;
    let second = Fake::new(&[]);
    let _second_shell = Shell::open(link, second.clone(), SIZE);
    second.is(Status::Connected).await;
    assert_eq!(server.sign_ins(), 2);
}

#[tokio::test]
async fn opening_again_does_not_use_the_old_sign_in() {
    let rules = Rules {
        shells: Shells::OnlyTheFirst,
        ..with_password()
    };
    let server = TestServer::start(0, rules).await.unwrap();
    let home = Home::new();
    let address = format!("tester@127.0.0.1:{}", server.port());
    let screen = Fake::new(&["right"]);
    let shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    type_in(&shell, "exit 1\r").await;
    screen.is(ended(1)).await;

    shell.input().send(Input::Reconnect).await.unwrap();
    screen.is(Status::Connected).await;
    type_in(&shell, "hostname\r").await;
    screen.sees("internal-test-host").await;
    assert_eq!(server.sign_ins(), 2);
    assert_eq!(screen.questions().len(), 1, "the password is still known");
    assert!(!screen.log.lock().unwrap().text.contains("run out"));
}

#[tokio::test]
async fn a_shell_that_cannot_share_gets_its_own_sign_in() {
    let rules = Rules {
        shells: Shells::OnlyTheFirst,
        ..with_password()
    };
    let server = TestServer::start(0, rules).await.unwrap();
    let home = Home::new();
    let link = home.link(&format!("tester@127.0.0.1:{}", server.port()));
    let first = Fake::new(&["right"]);
    let _first_shell = Shell::open(link.clone(), first.clone(), SIZE);
    first.is(Status::Connected).await;

    let second = Fake::new(&[]);
    let second_shell = Shell::open(link, second.clone(), SIZE);
    second.sees("run out").await;
    second.sees("Welcome").await;
    type_in(&second_shell, "hostname\r").await;
    second.sees("internal-test-host").await;
    assert_eq!(server.sign_ins(), 2);
    first.is(Status::Connected).await;
}

#[tokio::test]
async fn a_host_that_ends_every_shell_is_not_asked_forever() {
    let rules = Rules {
        shells: Shells::None,
        ..with_password()
    };
    let server = TestServer::start(0, rules).await.unwrap();
    let home = Home::new();
    let screen = Fake::new(&["right"]);
    let address = format!("tester@127.0.0.1:{}", server.port());
    let _shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    let refused = Status::Ended {
        code: Some(1),
        early: true,
    };
    screen.is(refused).await;
    screen.sees("run out").await;
    assert_eq!(server.sign_ins(), 1);
}

#[tokio::test]
async fn jump_hosts_lead_to_the_host() {
    let gate = TestServer::start(0, with_password()).await.unwrap();
    let rules = Rules {
        password: Some("inside".into()),
        ..Rules::default()
    };
    let inner = TestServer::start(0, rules).await.unwrap();
    let home = Home::new();
    let screen = Fake::new(&["right", "inside"]);
    let address = format!(
        "ssh -J tester@127.0.0.1:{} -p {} tester@localhost",
        gate.port(),
        inner.port()
    );
    let shell = Shell::open(home.link(&address), screen.clone(), SIZE);
    screen.is(Status::Connected).await;
    type_in(&shell, "hostname\r").await;
    screen.sees("internal-test-host").await;
    let log = screen.log.lock().unwrap();
    let keys: Vec<_> = log.host_keys.iter().map(|key| &key.fingerprint).collect();
    assert_eq!(keys, [&gate.fingerprint(), &inner.fingerprint()]);
}

#[tokio::test]
async fn a_start_command_replaces_the_shell() {
    let server = TestServer::start(0, with_password()).await.unwrap();
    let home = Home::new();
    let screen = Fake::new(&["right"]);
    let address = format!("tester@127.0.0.1:{}", server.port());
    let link = home.link_with(&address, Some("hostname"));
    let _shell = Shell::open(link, screen.clone(), SIZE);
    screen.is(ended(0)).await;
    screen.sees("internal-test-host").await;
}

#[tokio::test]
async fn a_host_that_is_not_there_is_reported() {
    let home = Home::new();
    let closed = TestServer::start(0, with_password()).await.unwrap().port();
    let screen = Fake::new(&[]);
    let _shell = Shell::open(
        home.link(&format!("tester@127.0.0.1:{closed}")),
        screen.clone(),
        SIZE,
    );
    assert!(screen.fails().await.contains("cannot be reached"));
}
