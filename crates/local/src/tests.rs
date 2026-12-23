//! These run a real shell, but never the one of the person with their profile.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use harborterm_ssh::{BoxFuture, Form, HostKey, Prompt, Secret};
use tokio::time::{sleep, timeout};

use super::*;

/// PowerShell takes a while on the machines of GitHub.
const PATIENCE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct Paper {
    seen: Mutex<Seen>,
    /// For the answers that a terminal gives by itself.
    input: Mutex<Option<mpsc::Sender<Input>>>,
}

#[derive(Default)]
struct Seen {
    text: String,
    messages: usize,
    status: Vec<Status>,
    /// How much text was there before the last status.
    before: usize,
}

impl Prompt for Paper {
    fn accept_host_key(&self, _: HostKey) -> BoxFuture<'_, bool> {
        unreachable!("this computer has no host key")
    }

    fn fill_in(&self, _: Form) -> BoxFuture<'_, Option<Vec<Secret>>> {
        unreachable!("this computer needs no sign-in")
    }
}

impl Screen for Paper {
    fn status(&self, status: Status) {
        let mut seen = lock(&self.seen);
        seen.before = seen.text.len();
        seen.status.push(status);
    }

    fn output(&self, data: Vec<u8>) -> BoxFuture<'_, ()> {
        let text = String::from_utf8_lossy(&data);
        // Windows asks where the cursor is, and waits for the answer.
        if text.contains("\x1b[6n")
            && let Some(input) = &*lock(&self.input)
        {
            input.try_send(typed("\x1b[1;1R")).unwrap();
        }
        let mut seen = lock(&self.seen);
        seen.text += &text;
        seen.messages += 1;
        Box::pin(std::future::ready(()))
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn typed(text: &str) -> Input {
    Input::Data(text.into())
}

struct Terminal {
    shell: LocalShell,
    paper: Arc<Paper>,
}

impl Terminal {
    fn open() -> Self {
        let mut command = command();
        if cfg!(windows) {
            command.arg("-NoProfile");
        } else {
            command = CommandBuilder::new("/bin/sh");
            command.env_remove("ENV");
        }
        Self::start(command)
    }

    fn start(command: CommandBuilder) -> Self {
        let paper = Arc::new(Paper::default());
        let size = Size {
            columns: 80,
            rows: 24,
        };
        let shell = LocalShell::start(command, paper.clone(), size);
        *lock(&paper.input) = Some(shell.input());
        Self { shell, paper }
    }

    async fn enter(&self, line: &str) {
        self.wait("the shell", |seen| {
            seen.status.last() == Some(&Status::Connected)
        })
        .await;
        let line = typed(&format!("{line}\r"));
        self.shell.input().send(line).await.unwrap();
    }

    async fn wait(&self, what: &str, is_there: impl Fn(&Seen) -> bool) {
        let wait = async {
            while !is_there(&lock(&self.paper.seen)) {
                sleep(Duration::from_millis(10)).await;
            }
        };
        if timeout(PATIENCE, wait).await.is_err() {
            let seen = lock(&self.paper.seen);
            panic!("waited for {what}: {:?} {:?}", seen.status, seen.text);
        }
    }

    async fn wait_for_text(&self, text: &str) {
        self.wait(text, |seen| seen.text.contains(text)).await;
    }

    async fn wait_for_end(&self) -> Option<u32> {
        let is_end = |status: &Status| matches!(status, Status::Ended { .. });
        self.wait("the end", |seen| seen.status.last().is_some_and(is_end))
            .await;
        match lock(&self.paper.seen).status.last() {
            Some(Status::Ended { code, early: false }) => *code,
            status => panic!("{status:?}"),
        }
    }

    /// The number of the shell. The line that asks for it does not have the
    /// text of the answer in it.
    async fn number(&self) -> u32 {
        let mark = if cfg!(windows) {
            "echo \"num$(1+1)ber:${PID}:\""
        } else {
            "echo num$((1+1))ber:$$:"
        };
        self.enter(mark).await;
        self.wait_for_text("num2ber:").await;
        self.wait("the number", |seen| number_in(&seen.text).is_some())
            .await;
        number_in(&lock(&self.paper.seen).text).unwrap()
    }
}

fn number_in(text: &str) -> Option<u32> {
    let (_, rest) = text.split_once("num2ber:")?;
    rest.split_once(':')?.0.parse().ok()
}

fn is_running(number: u32) -> bool {
    let output = if cfg!(windows) {
        std::process::Command::new("tasklist.exe")
            .args(["/NH", "/FI", &format!("PID eq {number}")])
            .output()
    } else {
        std::process::Command::new("ps")
            .args(["-o", "pid=", "-p", &number.to_string()])
            .output()
    };
    let output = String::from_utf8_lossy(&output.unwrap().stdout).into_owned();
    output.contains(&number.to_string())
}

async fn wait_until_gone(number: u32) {
    let wait = async {
        while is_running(number) {
            sleep(Duration::from_millis(50)).await;
        }
    };
    timeout(PATIENCE, wait).await.expect("the shell still runs");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_answers_and_opens_again_after_its_end() {
    let terminal = Terminal::open();
    let first = terminal.number().await;
    terminal.enter("exit 3").await;
    assert_eq!(terminal.wait_for_end().await, Some(3));

    // This one belongs to nobody.
    terminal
        .shell
        .input()
        .send(typed("exit 4\r"))
        .await
        .unwrap();
    terminal.shell.input().send(Input::Reconnect).await.unwrap();
    lock(&terminal.paper.seen).text.clear();
    let second = terminal.number().await;
    assert_ne!(first, second);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_terminal_ends_its_shell_but_not_the_half_typed_line() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("made");
    let terminal = Terminal::open();
    let number = terminal.number().await;
    assert!(is_running(number));

    let line = make(&file);
    let input = terminal.shell.input();
    input.send(typed(&line)).await.unwrap();
    // The shell shows what it has got.
    let end = "made";
    terminal.wait_for_text(end).await;
    drop((input, terminal));
    wait_until_gone(number).await;
    sleep(Duration::from_millis(200)).await;
    assert!(!file.exists());

    // The same line does work with Enter.
    let terminal = Terminal::open();
    terminal.enter(&line).await;
    timeout(PATIENCE, async {
        while !file.exists() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

/// A line that makes an empty file.
fn make(file: &Path) -> String {
    if cfg!(windows) {
        format!("[IO.File]::Create('{}').Close()", file.display())
    } else {
        format!(": > '{}'", file.display())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_knows_the_size_of_its_terminal() {
    let terminal = Terminal::open();
    terminal.number().await;
    terminal.shell.resize(Size {
        columns: 101,
        rows: 31,
    });
    let line = if cfg!(windows) {
        "$s = $Host.UI.RawUI.WindowSize; echo \"size $($s.Height) $($s.Width)\""
    } else {
        "echo size $(stty size)"
    };
    // The new size arrives next to the text and not in front of it.
    let wait = async {
        while !lock(&terminal.paper.seen).text.contains("size 31 101") {
            terminal.enter(line).await;
            sleep(Duration::from_millis(200)).await;
        }
    };
    timeout(PATIENCE, wait).await.expect("the new size");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_is_not_there_is_a_problem_to_show() {
    let terminal = Terminal::start(CommandBuilder::new("harborterm-has-no-such-program"));
    terminal
        .wait("the problem", |seen| {
            matches!(seen.status.last(), Some(Status::Failed { problem }) if problem.starts_with("The shell does not start"))
        })
        .await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn long_output_is_complete_and_comes_in_few_messages() {
    let terminal = Terminal::open();
    let start = Instant::now();
    terminal.enter("seq 1 100000; exit").await;
    assert_eq!(terminal.wait_for_end().await, Some(0));
    let time = start.elapsed();
    let seen = lock(&terminal.paper.seen);
    // Nothing comes after the end.
    assert_eq!(seen.before, seen.text.len());
    let (_, numbers) = seen.text.split_once("\r\n1\r\n").unwrap();
    // A busy Mac sometimes ends a line with two returns.
    let mut lines = numbers.lines().map(|line| line.trim_end_matches('\r'));
    for number in 2..=100_000 {
        assert_eq!(lines.next(), Some(number.to_string().as_str()));
    }
    // Without the short waits, it would be several times as many.
    let limit = 20 + time.as_millis() / GATHER.as_millis();
    let messages = seen.messages;
    assert!(messages as u128 <= limit, "{messages} messages in {time:?}");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_program_left_behind_does_not_hold_up_the_end() {
    let terminal = Terminal::open();
    terminal.enter("sleep 30 & exit").await;
    let end = timeout(Duration::from_secs(5), terminal.wait_for_end());
    assert_eq!(end.await.expect("the end comes at once"), Some(0));
}

#[test]
fn the_shell_of_the_person_gets_a_terminal_and_a_language() {
    let command = command();
    let has = |name: &str| command.get_env(name).is_some_and(|value| !value.is_empty());
    assert!(has("TERM"));
    if cfg!(target_os = "macos") {
        assert!(has("LANG") || has("LC_ALL") || has("LC_CTYPE"));
    }
    // Only a login shell reads the whole profile.
    assert_eq!(command.is_default_prog(), !cfg!(windows));
}
