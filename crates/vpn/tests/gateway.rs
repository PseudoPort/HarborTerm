//! The whole way through the real OpenConnect library, against our own small
//! gateway. Without the library there is nothing to test.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use harborterm_test_ssh_server::Cable;
use harborterm_test_vpn_gateway::{HOST, HOST_NAMES, Rules, TestGateway, USER};
use harborterm_vpn::{
    Certificate, Connection, EndReason, Error, FieldKind, Form, Gateway, Library, Line, Prompt,
    Protocol, Secret, connect,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(10);

/// CI sets this where the library has to be there.
fn library() -> Option<Arc<Library>> {
    match Library::find() {
        Ok(path) => Some(Library::load(&path).unwrap()),
        Err(error) if std::env::var_os("HARBORTERM_NEEDS_OPENCONNECT").is_some() => {
            panic!("{error}")
        }
        Err(_) => {
            eprintln!("Skipped, because OpenConnect is not installed.");
            None
        }
    }
}

#[derive(Default)]
struct Seen {
    forms: Vec<Form>,
    certificates: Vec<Certificate>,
}

/// Gives the prepared answers, one after the other.
struct Answers {
    answers: VecDeque<String>,
    trusted: String,
    seen: Arc<Mutex<Seen>>,
}

impl Prompt for Answers {
    fn accept_certificate(&mut self, certificate: &Certificate) -> bool {
        let mut seen = self.seen.lock().unwrap();
        seen.certificates.push(certificate.clone());
        certificate.fingerprint == self.trusted
    }

    fn fill_in(&mut self, form: &Form) -> Option<Vec<Secret>> {
        self.seen.lock().unwrap().forms.push(form.clone());
        form.fields
            .iter()
            .map(|_| self.answers.pop_front().map(Secret::new))
            .collect()
    }
}

fn rules() -> Rules {
    Rules {
        password: "correct".into(),
        ..Rules::default()
    }
}

struct Attempt {
    result: Result<Connection, Error>,
    seen: Arc<Mutex<Seen>>,
}

async fn attempt(
    library: &Arc<Library>,
    gateway: &TestGateway,
    port: u16,
    answers: &[&str],
) -> Attempt {
    let seen = Arc::<Mutex<Seen>>::default();
    let prompt = Answers {
        answers: answers.iter().map(ToString::to_string).collect(),
        trusted: gateway.fingerprint().to_owned(),
        seen: seen.clone(),
    };
    let address = Gateway {
        address: format!("https://127.0.0.1:{port}"),
        protocol: Protocol::AnyConnect,
    };
    let result = timeout(
        PATIENCE,
        connect(library.clone(), &address, Box::new(prompt)),
    )
    .await
    .expect("the sign-in got stuck");
    Attempt { result, seen }
}

/// Sends everything back, on this computer.
async fn echo() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let (mut read, mut write) = stream.split();
                let _ = tokio::io::copy(&mut read, &mut write).await;
            });
        }
    });
    port
}

async fn say(stream: &mut (impl AsyncReadExt + AsyncWriteExt + Unpin), text: &str) {
    stream.write_all(text.as_bytes()).await.unwrap();
    let mut answer = vec![0; text.len()];
    timeout(PATIENCE, stream.read_exact(&mut answer))
        .await
        .expect("no answer")
        .unwrap();
    assert_eq!(answer, text.as_bytes());
}

async fn wait_for(connection: &Connection, wanted: Line) {
    let mut line = connection.line();
    timeout(PATIENCE, line.wait_for(|line| *line == wanted))
        .await
        .unwrap_or_else(|_| panic!("the line never was {wanted:?}"))
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn signs_in_and_reaches_the_host_behind_the_gateway() {
    let Some(library) = library() else { return };
    let ports = HashMap::from([(22, echo().await)]);
    let gateway = TestGateway::start(0, Rules { ports, ..rules() })
        .await
        .unwrap();
    let port = gateway.port();
    let Attempt { result, seen } = attempt(&library, &gateway, port, &[USER, "correct"]).await;
    let connection = result.unwrap();

    {
        let seen = seen.lock().unwrap();
        assert_eq!(seen.certificates.len(), 1);
        let [form] = seen.forms.as_slice() else {
            panic!("{:?}", seen.forms)
        };
        let kinds: Vec<_> = form.fields.iter().map(|field| &field.kind).collect();
        assert_eq!(kinds, [&FieldKind::Text, &FieldKind::Password]);
    }
    let network = connection.network();
    assert_eq!(network.networks, ["198.18.77.0/24".parse().unwrap()]);
    assert_eq!(network.excluded, ["198.18.77.200/32".parse().unwrap()]);
    assert_eq!(network.domain.as_deref(), Some("corp.test"));
    let mut names = network.names.clone();
    names.sort();
    assert_eq!(names, ["corp.test", "db.test"]);
    assert_eq!(connection.until(), None);

    let stack = connection.stack();
    for name in HOST_NAMES.into_iter().chain(["db1"]) {
        assert_eq!(stack.resolve(name).await.unwrap(), [HOST], "{name}");
    }
    assert!(stack.resolve("nobody.corp.test").await.is_err());
    let mut stream = stack.connect((HOST, 22).into()).await.unwrap();
    say(&mut stream, "hello").await;

    // More than any buffer on the way.
    let data: Vec<u8> = (0..20_000_000u32).map(|i| (i % 251) as u8).collect();
    let (mut read, mut write) = tokio::io::split(stream);
    let sent = data.clone();
    tokio::spawn(async move { write.write_all(&sent).await });
    let mut received = vec![0; data.len()];
    timeout(PATIENCE * 6, read.read_exact(&mut received))
        .await
        .expect("the transfer got stuck")
        .unwrap();
    assert!(received == data, "the data changed on the way");

    assert_eq!(connection.disconnect().await, EndReason::Disconnected);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(gateway.sessions(), 0, "it did not sign off");
}

#[tokio::test(flavor = "multi_thread")]
async fn asks_for_the_group_and_then_for_the_code() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(
        0,
        Rules {
            code: Some("123456".into()),
            groups: vec!["Staff".into(), "Guests".into()],
            ..rules()
        },
    )
    .await
    .unwrap();
    let port = gateway.port();
    let answers = ["Guests", USER, "wrong", USER, "correct", "123456"];
    let Attempt { result, seen } = attempt(&library, &gateway, port, &answers).await;
    result.unwrap().disconnect().await;

    let forms = &seen.lock().unwrap().forms;
    let [group, first, second, code] = forms.as_slice() else {
        panic!("{forms:?}")
    };
    assert!(matches!(&group.fields[0].kind, FieldKind::Choice(groups) if groups.len() == 2));
    assert_eq!(first.error, None);
    assert_eq!(second.error.as_deref(), Some("Login failed."));
    assert_eq!(
        code.message.as_deref(),
        Some("Enter the code from your phone.")
    );
    assert_eq!(gateway.sign_ins(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn says_why_it_could_not_connect() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(0, rules()).await.unwrap();
    let port = gateway.port();
    // Nobody answers the second question.
    let wrong = attempt(&library, &gateway, port, &[USER, "wrong"]).await;
    assert!(matches!(wrong.result, Err(Error::Cancelled)));

    let nobody = attempt(&library, &gateway, 1, &[]).await;
    let Err(Error::SignIn(reason)) = nobody.result else {
        panic!("it signed in to nothing")
    };
    assert!(reason.contains("Failed to connect"), "{reason}");
    assert_eq!(gateway.sign_ins(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_stream_survives_a_lost_connection() {
    let Some(library) = library() else { return };
    let ports = HashMap::from([(22, echo().await)]);
    let gateway = TestGateway::start(0, Rules { ports, ..rules() })
        .await
        .unwrap();
    let cable = Cable::to(gateway.port()).await.unwrap();
    let connected = attempt(&library, &gateway, cable.port(), &[USER, "correct"]).await;
    let connection = connected.result.unwrap();
    let mut stream = connection.stack().connect((HOST, 22).into()).await.unwrap();
    say(&mut stream, "before").await;

    cable.pull();
    wait_for(&connection, Line::Down).await;
    stream.write_all(b"typed ").await.unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    cable.plug_in();
    // Like after the computer wakes up.
    connection.reconnect();
    wait_for(&connection, Line::Up).await;
    let mut answer = [0; 6];
    timeout(PATIENCE, stream.read_exact(&mut answer))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&answer, b"typed ");
    say(&mut stream, "after").await;

    // Also when the old connection still works.
    connection.reconnect();
    wait_for(&connection, Line::Down).await;
    wait_for(&connection, Line::Up).await;
    say(&mut stream, "and again").await;
    assert_eq!(gateway.sign_ins(), 1);
    assert_eq!(gateway.tunnels(), 3);
    assert_eq!(connection.disconnect().await, EndReason::Disconnected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_is_over_needs_a_new_sign_in() {
    let Some(library) = library() else { return };
    let limit = Duration::from_secs(3600);
    let gateway = TestGateway::start(
        0,
        Rules {
            time_limit: Some(limit),
            ..rules()
        },
    )
    .await
    .unwrap();
    let connected = attempt(&library, &gateway, gateway.port(), &[USER, "correct"]).await;
    let mut connection = connected.result.unwrap();
    let left = connection
        .until()
        .unwrap()
        .duration_since(SystemTime::now());
    let left = left.unwrap();
    assert!(left > limit - PATIENCE && left <= limit, "{left:?}");

    gateway.end_sessions();
    connection.reconnect();
    let reason = timeout(PATIENCE, connection.ended())
        .await
        .expect("it still tries");
    assert_eq!(reason, EndReason::SessionExpired);
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnecting_works_while_the_connection_is_lost() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(0, rules()).await.unwrap();
    let cable = Cable::to(gateway.port()).await.unwrap();
    let connected = attempt(&library, &gateway, cable.port(), &[USER, "correct"]).await;
    let connection = connected.result.unwrap();
    cable.pull();
    wait_for(&connection, Line::Down).await;
    let reason = timeout(PATIENCE, connection.disconnect()).await.unwrap();
    assert_eq!(reason, EndReason::Disconnected);
}
