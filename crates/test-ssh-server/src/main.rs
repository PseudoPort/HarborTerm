//! harborterm-test-ssh-server PORT [PUBLIC_KEY_FILE]
//!
//! Lets `tester` in with the password from HARBORTERM_SSH_PASSWORD, or with
//! the key. With HARBORTERM_SSH_SHELLS=first, only the first shell of each
//! connection can run, and with none, no shell can. HARBORTERM_SSH_FILES is the
//! folder that it offers over SFTP. The host key is new every time. The output
//! is its fingerprint and the port, which is a free one for port 0.

use harborterm_test_ssh_server::{Rules, Shells, TestServer};
use russh::keys::load_public_key;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let mut args = std::env::args().skip(1);
    let port = args.next().ok_or("which port?")?.parse()?;
    let rules = Rules {
        password: Some(std::env::var("HARBORTERM_SSH_PASSWORD")?),
        key: args.next().map(load_public_key).transpose()?,
        shells: match std::env::var("HARBORTERM_SSH_SHELLS").as_deref() {
            Ok("first") => Shells::OnlyTheFirst,
            Ok("none") => Shells::None,
            _ => Shells::All,
        },
        files: std::env::var_os("HARBORTERM_SSH_FILES").map(Into::into),
        ..Rules::default()
    };
    let server = TestServer::start(port, rules).await?;
    println!("{}\n{}", server.fingerprint(), server.port());
    std::future::pending().await
}
