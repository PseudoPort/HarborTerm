use std::error::Error;
use std::io::{IsTerminal, Write, stderr, stdin};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use harborterm_core::{HostAddress, Route, pick_route};
use harborterm_vpn::{
    Certificate, Connection, FieldKind, Form, Level, Library, Network, Prompt, Secret, connect,
};

use crate::ssh;

const HELP: &str = "\
harborterm-vpn-test GATEWAY [options]

Signs in to a VPN gateway and prints the networks and names behind it.

  --user NAME           user name for the gateway
  --group NAME          group, when the gateway has more than one
  --accept-cert PIN     go on without a question when the certificate is this one
  --ssh ADDRESS         open SSH to a host behind the VPN, such as me@db1:22
  --key FILE            private key for SSH, or else it asks for a password
  --accept-host-key FP  go on without a question when the SSH host key is this one
  --run COMMAND         what to run over SSH (default: hostname)
  --stay SECONDS        keep the VPN open for some time before it disconnects
  --library FILE        libopenconnect-5.dll (default: next to this program,
                        then target\\openconnect\\bin)
  -v, -vv               more of OpenConnect's own messages

Passwords are asked for on the screen. For automatic tests they can also come
from HARBORTERM_VPN_PASSWORD and HARBORTERM_SSH_PASSWORD.";

type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

#[derive(Default)]
struct Options {
    gateway: String,
    user: Option<String>,
    group: Option<String>,
    accept_cert: Option<String>,
    ssh: Option<HostAddress>,
    key: Option<PathBuf>,
    accept_host_key: Option<String>,
    command: Option<String>,
    stay: Duration,
    library: Option<PathBuf>,
    verbose: u8,
}

fn read_options(mut args: impl Iterator<Item = String>) -> Result<Options> {
    let mut options = Options::default();
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--user" => options.user = Some(value()?),
            "--group" => options.group = Some(value()?),
            "--accept-cert" => options.accept_cert = Some(value()?),
            "--ssh" => options.ssh = Some(HostAddress::parse(&value()?)?),
            "--key" => options.key = Some(value()?.into()),
            "--accept-host-key" => options.accept_host_key = Some(value()?),
            "--run" => options.command = Some(value()?),
            "--stay" => options.stay = Duration::from_secs(value()?.parse()?),
            "--library" => options.library = Some(value()?.into()),
            "-v" => options.verbose = 1,
            "-vv" => options.verbose = 2,
            _ if arg.starts_with('-') || !options.gateway.is_empty() => {
                return Err(format!("unknown option {arg}").into());
            }
            _ => options.gateway = arg,
        }
    }
    if options.gateway.is_empty() {
        return Err("which gateway?".into());
    }
    Ok(options)
}

pub fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    let result = read_options(args.into_iter()).and_then(|options| {
        tokio::runtime::Runtime::new()?.block_on(async {
            tokio::select! {
                result = run(options) => result,
                _ = tokio::signal::ctrl_c() => Err("stopped".into()),
            }
        })
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Failed: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(options: Options) -> Result<()> {
    let library = Library::load(&match &options.library {
        Some(path) => path.clone(),
        None => find_library()?,
    })?;
    let answers = Answers {
        user: options.user.clone(),
        group: options.group.clone(),
        password: secret_from("HARBORTERM_VPN_PASSWORD"),
        accept_cert: options.accept_cert.clone(),
        level: match options.verbose {
            0 => Level::Info,
            1 => Level::Debug,
            _ => Level::Trace,
        },
        quiet: options.verbose == 0,
    };

    let start = Instant::now();
    println!("Signing in to {}", options.gateway);
    let mut connection = connect(library, &options.gateway, Box::new(answers)).await?;
    println!("Connected after {} ms", start.elapsed().as_millis());
    show(connection.network());

    // The VPN has to close in the normal way, also when SSH fails.
    let result = after_connect(&options, &mut connection).await;
    println!("Disconnecting");
    let reason = connection.disconnect().await;
    println!("The session has ended: {reason:?}");
    result
}

async fn after_connect(options: &Options, connection: &mut Connection) -> Result<()> {
    if let Some(address) = &options.ssh {
        open_ssh(options, address, connection).await?;
    }
    if !options.stay.is_zero() {
        println!("Staying connected for {} s", options.stay.as_secs());
        tokio::select! {
            () = tokio::time::sleep(options.stay) => {}
            reason = connection.ended() => {
                return Err(format!("the session ended too early: {reason:?}").into());
            }
        }
    }
    Ok(())
}

async fn open_ssh(options: &Options, address: &HostAddress, vpn: &Connection) -> Result<()> {
    let scope = vpn.network().scope("this VPN");
    match pick_route(&address.host, &[scope]) {
        Route::Vpn { reason, .. } => println!("\n{} is behind this VPN: {reason:?}", address.host),
        Route::Direct => println!(
            "\nThe gateway does not list {}. Trying it through the VPN anyway.",
            address.host
        ),
    }

    let limit = Duration::from_secs(20);
    let addresses = tokio::time::timeout(limit, vpn.stack().resolve(&address.host))
        .await
        .map_err(|_| "the VPN's name servers did not answer")??;
    let ip = *addresses.first().ok_or("the name has no address")?;
    if ip.to_string() != address.host {
        println!("Its address is {ip}");
    }

    let start = Instant::now();
    let target = SocketAddr::new(ip, address.port);
    let stream = tokio::time::timeout(limit, vpn.stack().connect(target))
        .await
        .map_err(|_| format!("{target} did not answer"))??;
    println!("{target} answered after {} ms", start.elapsed().as_millis());

    let user = match &address.user {
        Some(user) => user.clone(),
        None => ask("SSH user: ")?,
    };
    let code = ssh::run(
        stream,
        ssh::Login {
            user,
            key: options.key.clone(),
            password: secret_from("HARBORTERM_SSH_PASSWORD"),
            accept_host_key: options.accept_host_key.clone(),
        },
        options.command.as_deref().unwrap_or("hostname"),
    )
    .await?;
    if code != 0 {
        return Err(format!("the command ended with code {code}").into());
    }
    Ok(())
}

fn show(network: &Network) {
    fn line<T: ToString>(label: &str, values: &[T]) {
        let values: Vec<_> = values.iter().map(T::to_string).collect();
        let text = if values.is_empty() {
            "none".to_owned()
        } else {
            values.join(", ")
        };
        println!("  {label:<18}{text}");
    }
    println!("\nWhat the gateway sent:");
    line("Our address", &network.addresses);
    line("Networks", &network.networks);
    line("Not through VPN", &network.excluded);
    line("Name servers", &network.dns_servers);
    line("Names", &network.names);
    line("Domain", network.domain.as_slice());
    line("Packet size", &[network.mtu]);
}

fn find_library() -> Result<PathBuf> {
    const NAME: &str = "libopenconnect-5.dll";
    let next_to_us = std::env::current_exe()?.with_file_name(NAME);
    let from_source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/openconnect/bin")
        .join(NAME);
    [next_to_us, from_source]
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(|| {
            format!("{NAME} is missing. Run native\\openconnect\\build-windows.ps1").into()
        })
}

fn secret_from(variable: &str) -> Option<Secret> {
    std::env::var(variable).ok().map(Secret::new)
}

pub fn ask(question: &str) -> std::io::Result<String> {
    eprint!("{question}");
    stderr().flush()?;
    let mut line = String::new();
    stdin().read_line(&mut line)?;
    Ok(line.trim().to_owned())
}

pub fn ask_yes(question: &str) -> bool {
    ask(&format!("{question} [y/N] ")).is_ok_and(|answer| answer.eq_ignore_ascii_case("y"))
}

pub fn ask_hidden(question: &str) -> std::io::Result<Secret> {
    // It would wait for the keyboard even when nobody is there.
    if !stdin().is_terminal() {
        return Err(std::io::Error::other("nobody is here to type a password"));
    }
    rpassword::prompt_password(question).map(Secret::new)
}

/// Answers from the options first, and then from the person.
struct Answers {
    user: Option<String>,
    group: Option<String>,
    password: Option<Secret>,
    accept_cert: Option<String>,
    level: Level,
    quiet: bool,
}

impl Prompt for Answers {
    fn accept_certificate(&mut self, certificate: &Certificate) -> bool {
        let Certificate {
            host,
            fingerprint,
            problem,
        } = certificate;
        if let Some(expected) = &self.accept_cert {
            let same = expected == fingerprint;
            if !same {
                eprintln!("The certificate is {fingerprint}, not the one you gave.");
            }
            return same;
        }
        eprintln!("\nThis computer does not trust the certificate of {host}.");
        eprintln!("  Reason:      {problem}\n  Fingerprint: {fingerprint}");
        ask_yes("Go on?")
    }

    fn fill_in(&mut self, form: &Form) -> Option<Vec<Secret>> {
        for text in [&form.banner, &form.message, &form.error]
            .into_iter()
            .flatten()
        {
            println!("Gateway: {text}");
        }
        let mut answers = Vec::new();
        for field in &form.fields {
            // Every ready answer goes out once. A second question for it means
            // that the gateway did not accept it.
            let answer = match &field.kind {
                FieldKind::Choice(choices) => {
                    let wanted = self.group.take().map(Ok).unwrap_or_else(|| {
                        let labels: Vec<_> = choices.iter().map(|c| c.label.as_str()).collect();
                        ask(&format!("{} ({}): ", field.label, labels.join(", ")))
                    });
                    let wanted = wanted.ok()?;
                    let choice = choices
                        .iter()
                        .find(|choice| choice.label == wanted || choice.name == wanted);
                    let Some(choice) = choice else {
                        eprintln!("There is no choice {wanted}.");
                        return None;
                    };
                    Secret::new(choice.name.clone())
                }
                FieldKind::Text => match self.user.take() {
                    Some(user) => Secret::new(user),
                    None => Secret::new(ask(&format!("{} ", field.label)).ok()?),
                },
                FieldKind::Password => match self.password.take() {
                    Some(password) => password,
                    None => ask_hidden(&format!("{} ", field.label)).ok()?,
                },
            };
            if answer.is_empty() {
                return None;
            }
            answers.push(answer);
        }
        Some(answers)
    }

    fn log_level(&self) -> Level {
        self.level
    }

    fn log(&mut self, level: Level, message: &str) {
        if !self.quiet || level == Level::Error {
            eprintln!("  openconnect: {message}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(args: &[&str]) -> Result<Options> {
        read_options(args.iter().map(ToString::to_string))
    }

    #[test]
    fn reads_the_options() {
        let options = read(&["vpn.example", "--user", "me", "--ssh", "root@db1:2222"]).unwrap();
        assert_eq!(options.gateway, "vpn.example");
        assert_eq!(options.user.as_deref(), Some("me"));
        assert_eq!(options.ssh.unwrap().port, 2222);
        for wrong in [
            &["--user", "me"][..],
            &["vpn.example", "--user"],
            &["vpn.example", "--unknown"],
            &["vpn.example", "vpn2.example"],
        ] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
    }
}
