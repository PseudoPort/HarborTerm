//! The whole way through the real OpenConnect library, against our own small
//! gateway. Without the library there is nothing to test.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use harborterm_test_ssh_server::Cable;
use harborterm_test_vpn_gateway::{
    HOST, HOST_NAMES, Refusal, Rules, TestGateway, USER, WebSignIn, sign_in_like_a_browser,
};
use harborterm_vpn::{
    Cause, Certificate, Connection, EndReason, Error, Event, FieldKind, Form, Gateway, Library,
    Line, Options, Prompt, Protocol, Report, Secret, SignInWindow, State, Vpn, WebPage,
    WindowClosed, connect,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(10);
const NO_FORM: &str = "Error: XML response has no \"auth\" node";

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
    /// The addresses of web pages.
    pages: Vec<String>,
}

/// Gives the prepared answers, one after the other.
struct Answers {
    answers: VecDeque<String>,
    trusted: String,
    seen: Arc<Mutex<Seen>>,
}

/// The pages that somebody sees in a window during the sign-in.
struct Window(VecDeque<WebPage>);

impl SignInWindow for Window {
    fn next_page(&mut self, _: Duration) -> Result<Option<WebPage>, WindowClosed> {
        self.0.pop_front().map(Some).ok_or(WindowClosed)
    }
}

impl Prompt for Answers {
    fn accept_certificate(&mut self, certificate: &Certificate) -> bool {
        let mut seen = self.seen.lock().unwrap();
        seen.certificates.push(certificate.clone());
        certificate.fingerprint == self.trusted
    }

    fn open_browser(&mut self, address: &str) -> Result<(), String> {
        self.seen.lock().unwrap().pages.push(address.to_owned());
        let password = self.answers.pop_front().unwrap_or_default();
        let address = address.to_owned();
        if password == "no browser" {
            return Err(password);
        }
        std::thread::spawn(move || sign_in_like_a_browser(&address, &password).map(drop));
        Ok(())
    }

    fn open_window(&mut self, address: &str) -> Result<Box<dyn SignInWindow>, String> {
        self.seen.lock().unwrap().pages.push(address.to_owned());
        let first = WebPage {
            address: address.to_owned(),
            ..WebPage::default()
        };
        let password = self.answers.pop_front().unwrap_or_default();
        let last = sign_in_like_a_browser(address, &password).ok();
        let last = last.map(|landing| WebPage {
            address: landing.address,
            cookies: landing
                .cookie
                .map(|(name, value)| (name, Secret::new(value)))
                .into_iter()
                .collect(),
            ..WebPage::default()
        });
        Ok(Box::new(Window([first].into_iter().chain(last).collect())))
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

fn sign_in(
    library: &Arc<Library>,
    gateway: &TestGateway,
    port: u16,
    answers: &[&str],
) -> (
    Arc<Mutex<Seen>>,
    impl Future<Output = Result<Connection, Error>> + use<>,
) {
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
    let library = library.clone();
    let sign_in = async move { connect(library, &address, Box::new(prompt)).await };
    (seen, sign_in)
}

async fn attempt(
    library: &Arc<Library>,
    gateway: &TestGateway,
    port: u16,
    answers: &[&str],
) -> Attempt {
    let (seen, sign_in) = sign_in(library, gateway, port, answers);
    let result = timeout(PATIENCE, sign_in).await;
    Attempt {
        result: result.expect("the sign-in got stuck"),
        seen,
    }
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
    let FieldKind::Choice(groups) = &group.fields[0].kind else {
        panic!("{group:?}")
    };
    let groups: Vec<_> = groups
        .iter()
        .map(|g| (g.name.as_str(), g.is_usual))
        .collect();
    assert_eq!(groups, [("Staff", true), ("Guests", false)]);
    assert_eq!(first.error, None);
    assert_eq!(second.error.as_deref(), Some("Login failed."));
    assert_eq!(first.steps, [""; 0]);
    assert_eq!(
        second.steps[1..],
        [
            "POST /, 200, text/xml",
            "Form: 0 text, 0 password, 1 of 2 to pick",
            "Another group than the usual one",
            "POST /, 200, text/xml",
            "Form: 1 text, 1 password",
            "POST /, 200, text/xml",
            "Form: 1 text, 1 password, with the error \"login failed\"",
        ]
    );
    assert_eq!(
        code.message.as_deref(),
        Some("Enter the code from your phone.")
    );
    assert_eq!(gateway.sign_ins(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn knows_the_usual_group_and_shows_a_hidden_code() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(
        0,
        Rules {
            code: Some("123456".into()),
            groups: vec!["Staff".into(), "Guests".into(), "Admins".into()],
            usual_group: Some("Guests".into()),
            has_hidden_code: true,
            ..rules()
        },
    )
    .await
    .unwrap();
    let answers = ["Guests", USER, "correct", "123456"];
    let Attempt { result, seen } = attempt(&library, &gateway, gateway.port(), &answers).await;
    result.unwrap().disconnect().await;

    let forms = &seen.lock().unwrap().forms;
    let [group, _, code] = forms.as_slice() else {
        panic!("{forms:?}")
    };
    let FieldKind::Choice(groups) = &group.fields[0].kind else {
        panic!("{group:?}")
    };
    let usual = groups.iter().filter(|group| group.is_usual);
    assert_eq!(usual.map(|g| &g.name).collect::<Vec<_>>(), ["Guests"]);
    let [field] = code.fields.as_slice() else {
        panic!("{code:?}")
    };
    assert_eq!(
        (field.label.as_str(), &field.kind),
        ("Code", &FieldKind::Password)
    );
}

/// One test for all of it, because the library can wait for only one browser at
/// a time on a computer.
#[tokio::test(flavor = "multi_thread")]
async fn signs_in_with_the_browser() {
    let Some(library) = library() else { return };
    let rules = Rules {
        web: Some(WebSignIn::Browser),
        groups: vec!["Staff".into(), "Admins".into()],
        ..rules()
    };
    let gateway = TestGateway::start(0, rules).await.unwrap();
    let sign_in = |answers: &'static [&str]| attempt(&library, &gateway, gateway.port(), answers);

    // For the second group, the library has to start over.
    for (sign_ins, group) in [(1, ["Staff", "correct"]), (2, ["Admins", "correct"])] {
        let attempt = attempt(&library, &gateway, gateway.port(), &group).await;
        assert_eq!(attempt.result.unwrap().network().addresses.len(), 1);
        assert_eq!(gateway.sign_ins(), sign_ins);
        let seen = attempt.seen.lock().unwrap();
        assert_eq!((seen.forms.len(), seen.pages.len()), (1, 1));
    }

    // Nobody waits for a browser after these.
    let cancelled = sign_in(&[]).await;
    assert!(matches!(cancelled.result, Err(Error::Cancelled)));
    let failed = sign_in(&["Staff", "no browser"]).await;
    let Err(Error::SignIn { reason, .. }) = &failed.result else {
        panic!("{:?}", failed.result.err());
    };
    assert_eq!(reason, "no browser");
}

#[tokio::test(flavor = "multi_thread")]
async fn signs_in_with_a_window_of_the_app() {
    let Some(library) = library() else { return };
    let rules = Rules {
        web: Some(WebSignIn::Window),
        groups: vec!["Staff".into(), "Admins".into()],
        ..rules()
    };
    let gateway = TestGateway::start(0, rules).await.unwrap();
    let sign_in = |answers: &'static [&str]| attempt(&library, &gateway, gateway.port(), answers);

    let attempt = sign_in(&["Admins", "correct"]).await;
    assert_eq!(attempt.result.unwrap().network().addresses.len(), 1);
    assert_eq!(gateway.sign_ins(), 1);
    assert_eq!(attempt.seen.lock().unwrap().pages.len(), 1);

    let closed = sign_in(&["Admins", "wrong"]).await;
    assert!(matches!(closed.result, Err(Error::Cancelled)));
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
    let Err(Error::SignIn { reason, .. }) = nobody.result else {
        panic!("it signed in to nothing")
    };
    assert!(reason.contains("Failed to connect"), "{reason}");
    assert_eq!(gateway.sign_ins(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn says_what_is_wrong_when_there_is_no_form() {
    let Some(library) = library() else { return };
    let login = [USER, "correct"].as_slice();
    let cases = [
        (
            Refusal::WebPage("/remote/login"),
            [].as_slice(),
            "the type Fortinet",
            [
                "POST /, 302",
                "GET /, 302",
                "GET /remote/login, 200, text/html, <html>",
                NO_FORM,
            ]
            .as_slice(),
        ),
        (
            Refusal::WebPage("/corp/"),
            &[],
            "Check the type and the address",
            &[
                "POST /, 302",
                "GET /, 302",
                "GET /(another page), 200, text/html, <html>",
                NO_FORM,
            ],
        ),
        (
            Refusal::NotForPrograms,
            &[],
            "the error 404",
            &[
                "POST /, 404",
                "Error: Unexpected 404 result from server",
                "GET /, 200, text/html, <html>",
                NO_FORM,
            ],
        ),
        (
            Refusal::AfterPassword(""),
            login,
            "after your answer",
            &[
                "POST /, 200, text/xml",
                "Form: 1 text, 1 password",
                "POST /, 200, text/xml",
                NO_FORM,
            ],
        ),
        (
            Refusal::AfterPassword("Login failed."),
            login,
            "the gateway says \"Login failed\". Check the user name",
            &[
                "POST /, 200, text/xml",
                "Form: 1 text, 1 password",
                "POST /, 200, text/xml, <error 15>",
                "Error: the gateway says \"login failed\"",
                NO_FORM,
            ],
        ),
        (
            Refusal::AfterPassword("Sorry tester, ask Corp."),
            login,
            "the gateway says \"Sorry tester, ask Corp\"",
            &[
                "POST /, 200, text/xml",
                "Form: 1 text, 1 password",
                "POST /, 200, text/xml, <error 15>",
                "Error: the gateway says something that only the app shows",
                NO_FORM,
            ],
        ),
        (
            Refusal::Scan,
            &[],
            "wants to check this computer",
            &[
                "POST /, 200, text/xml",
                "The gateway asks for a check of this computer",
            ],
        ),
        (
            Refusal::Certificate,
            &[],
            "wants a certificate",
            &[
                "POST /, 200, text/xml",
                "The gateway asks for a client certificate",
                "POST /, 200, text/xml, <error 15>",
                "Error: the gateway says \"certificate validation failure\"",
                NO_FORM,
                "GET /, 200, text/html, <html>",
                NO_FORM,
            ],
        ),
    ];
    for (refusal, answers, cause, expected) in cases {
        let rules = Rules {
            refusal: Some(refusal),
            ..rules()
        };
        let gateway = TestGateway::start(0, rules).await.unwrap();
        let refused = attempt(&library, &gateway, gateway.port(), answers).await;
        let Err(Error::SignIn { reason, steps }) = refused.result else {
            panic!("{refusal:?} let somebody in")
        };
        assert!(reason.contains(cause), "{refusal:?}: {reason}");
        assert!(steps[0].starts_with("OpenConnect v"), "{steps:?}");
        assert!(steps[0].ends_with(", anyconnect"), "{steps:?}");
        assert_eq!(steps[1..], *expected, "{refusal:?}");
    }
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

const OPTIONS: Options = Options {
    reconnect: true,
    stay_active: true,
};
const RIGHT: [&str; 2] = [USER, "correct"];

async fn report(vpn: &Vpn, what: &str, wanted: impl Fn(&Report) -> bool) -> Report {
    let mut report = vpn.report();
    let found = timeout(PATIENCE, report.wait_for(wanted)).await;
    match found {
        Ok(report) => report.unwrap().clone(),
        Err(_) => panic!("no {what}: {:?}", vpn.report().borrow()),
    }
}

fn events(report: &Report) -> Vec<Event> {
    report.log.iter().map(|entry| entry.event.clone()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn everybody_who_waits_shares_one_sign_in() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(0, rules()).await.unwrap();
    let vpn = Arc::new(Vpn::new(OPTIONS));
    let join = |vpn: Arc<Vpn>| {
        let sign_in = sign_in(&library, &gateway, gateway.port(), &RIGHT).1;
        tokio::spawn(async move { vpn.connect(|| sign_in).await.map(drop) })
    };
    let waiting = [join(vpn.clone()), join(vpn.clone()), join(vpn.clone())];
    for one in waiting {
        one.await.unwrap().unwrap();
    }
    assert_eq!(gateway.sign_ins(), 1);
    let on = report(&vpn, "session", |report| report.session.is_some()).await;
    assert_eq!(on.state, State::Connected);
    assert_eq!(on.session.unwrap().addresses, ["198.18.88.1"]);

    // The old session works until the new one is there.
    let old = vpn.stack().unwrap();
    let again = sign_in(&library, &gateway, gateway.port(), &RIGHT).1;
    let new = vpn.renew(|| again).await.unwrap();
    assert_eq!(gateway.sign_ins(), 2);
    assert!(!new.is_closed());
    timeout(PATIENCE, async {
        while !old.is_closed() || gateway.sessions() > 1 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the old session stays");

    vpn.disconnect().await;
    assert!(vpn.was_switched_off() && vpn.stack().is_none());
    let off = vpn.report().borrow().clone();
    assert_eq!((off.state, off.problem.as_deref()), (State::Off, None));
    let expected = [Event::SignedIn, Event::SignedIn, Event::Disconnected];
    assert_eq!(events(&off), expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replaced_session_does_not_speak_for_the_new_one() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(0, rules()).await.unwrap();
    let vpn = Vpn::new(OPTIONS);
    let sign_in = || sign_in(&library, &gateway, gateway.port(), &RIGHT).1;
    vpn.connect(sign_in).await.unwrap();
    vpn.renew(sign_in).await.unwrap();
    // The first session is still signing off.
    vpn.disconnect().await;
    timeout(PATIENCE, async {
        while gateway.sessions() > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("a session stays");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let expected = [Event::SignedIn, Event::SignedIn, Event::Disconnected];
    assert_eq!(events(&vpn.report().borrow()), expected);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_stops_when_nobody_waits_for_it() {
    let vpn = Vpn::new(OPTIONS);
    let endless = || std::future::pending::<Result<Connection, Error>>();
    let wait = timeout(Duration::from_millis(100), vpn.connect(endless));
    assert!(wait.await.is_err());
    report(&vpn, "end", |report| report.state == State::Off).await;

    // The person can also stop it.
    let (result, ()) = tokio::join!(vpn.connect(endless), async {
        report(&vpn, "sign-in", |report| report.state == State::SigningIn).await;
        vpn.disconnect().await;
    });
    assert!(matches!(*result.err().unwrap(), Error::Cancelled));
    let off = report(&vpn, "end", |report| report.state == State::Off).await;
    assert_eq!(off.problem, None);

    let refused = || {
        std::future::ready(Err(Error::SignIn {
            reason: "no".into(),
            steps: vec!["a step".into()],
        }))
    };
    assert!(vpn.connect(refused).await.is_err());
    let off = vpn.report().borrow().clone();
    assert_eq!(off.problem.as_deref(), Some("the sign-in failed: no"));
    assert_eq!(off.steps, ["a step"]);
    let wait = timeout(Duration::from_millis(100), vpn.connect(endless));
    assert!(wait.await.is_err());
    assert_eq!(vpn.report().borrow().steps, [""; 0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drop_heals_by_itself_and_an_ended_session_asks_again() {
    let Some(library) = library() else { return };
    let ports = HashMap::from([(22, echo().await)]);
    let gateway = TestGateway::start(0, Rules { ports, ..rules() })
        .await
        .unwrap();
    let cable = Cable::to(gateway.port()).await.unwrap();
    let vpn = Vpn::new(OPTIONS);
    let first = sign_in(&library, &gateway, cable.port(), &RIGHT).1;
    let stack = vpn.connect(|| first).await.unwrap();
    let mut stream = stack.connect((HOST, 22).into()).await.unwrap();
    say(&mut stream, "before").await;

    cable.pull();
    report(&vpn, "drop", |report| report.state == State::Reconnecting).await;
    assert!(vpn.stack().is_some(), "new streams have to wait as well");
    cable.plug_in();
    let healed = report(&vpn, "end of the drop", |report| {
        report.state == State::Connected
    })
    .await;
    let Some(Event::Back { cause, streams, .. }) = events(&healed).pop() else {
        panic!("{healed:?}")
    };
    assert_eq!((cause, streams), (Cause::Unknown, 1));
    say(&mut stream, "after").await;

    gateway.end_sessions();
    cable.pull();
    cable.plug_in();
    let ended = report(&vpn, "end", |report| report.state == State::NeedsSignIn).await;
    assert_eq!(ended.session, None);
    assert!(vpn.stack().is_none() && !vpn.was_switched_off());
    let mut rest = Vec::new();
    let end = timeout(PATIENCE, stream.read_to_end(&mut rest)).await;
    end.expect("the stream waits forever").unwrap_err();

    let second = sign_in(&library, &gateway, cable.port(), &RIGHT).1;
    vpn.connect(|| second).await.unwrap();
    assert_eq!(gateway.sign_ins(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_certificate_is_a_question_for_the_person() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(0, rules()).await.unwrap();
    let port = gateway.port();
    let cable = Cable::to(port).await.unwrap();
    let vpn = Vpn::new(OPTIONS);
    let first = sign_in(&library, &gateway, cable.port(), &RIGHT).1;
    vpn.connect(|| first).await.unwrap();

    cable.pull();
    drop(gateway);
    let gateway = TestGateway::start(port, rules()).await.unwrap();
    cable.plug_in();
    let waiting = report(&vpn, "warning", |report| report.problem.is_some()).await;
    // The right gateway may still come back.
    assert_eq!(waiting.state, State::Reconnecting);
    assert!(waiting.session.is_some());

    // Whoever gives up is back where they were.
    let nothing = sign_in(&library, &gateway, cable.port(), &[]).1;
    let cancelled = vpn.renew(|| nothing).await;
    assert!(matches!(*cancelled.err().unwrap(), Error::Cancelled));
    assert_eq!(vpn.report().borrow().problem, waiting.problem);

    let second = sign_in(&library, &gateway, cable.port(), &RIGHT).1;
    vpn.renew(|| second).await.unwrap();
    let on = report(&vpn, "session", |report| report.state == State::Connected).await;
    assert_eq!(on.problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_drop_ends_it_when_the_person_wants_that() {
    let Some(library) = library() else { return };
    let gateway = TestGateway::start(0, rules()).await.unwrap();
    let cable = Cable::to(gateway.port()).await.unwrap();
    let vpn = Vpn::new(Options {
        reconnect: false,
        ..OPTIONS
    });
    let first = sign_in(&library, &gateway, cable.port(), &RIGHT).1;
    vpn.connect(|| first).await.unwrap();
    cable.pull();
    let off = report(&vpn, "end", |report| report.state == State::Off).await;
    assert_eq!(off.problem.as_deref(), Some("the connection got lost"));
}
