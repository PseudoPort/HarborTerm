//! harborterm-test-vpn-gateway PORT [HOST_PORT=PORT_HERE]...
//!
//! Lets `tester` in with the password from HARBORTERM_VPN_PASSWORD, and then
//! asks for the one-time code from HARBORTERM_VPN_CODE, if there is one.
//! HARBORTERM_VPN_GROUPS is a list with commas, and HARBORTERM_VPN_MINUTES is
//! the time limit of a session. With HARBORTERM_VPN_WEB=browser or =window, the
//! person signs in on a web page instead.
//!
//! The ports lead from the host behind the gateway to this computer. The output
//! is the fingerprint of the certificate and the port, which is a free one for
//! port 0.
//!
//! A line on the standard input ends all sessions.

use std::time::Duration;

use harborterm_test_vpn_gateway::{Rules, TestGateway, WebSignIn};
use tokio::io::{AsyncBufReadExt, BufReader, stdin};

type Error = Box<dyn std::error::Error + Send + Sync>;

#[tokio::main]
async fn main() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let port = args.next().ok_or("which port?")?.parse()?;
    let ports = args.map(|pair| {
        let (inside, here) = pair.split_once('=').ok_or("a port needs a =")?;
        Ok((inside.parse()?, here.parse()?))
    });
    let groups = std::env::var("HARBORTERM_VPN_GROUPS").unwrap_or_default();
    let minutes = std::env::var("HARBORTERM_VPN_MINUTES").ok();
    let minutes = minutes.map(|minutes| minutes.parse()).transpose()?;
    let rules = Rules {
        password: std::env::var("HARBORTERM_VPN_PASSWORD")?,
        code: std::env::var("HARBORTERM_VPN_CODE").ok(),
        groups: groups.split_terminator(',').map(Into::into).collect(),
        usual_group: std::env::var("HARBORTERM_VPN_USUAL_GROUP").ok(),
        has_hidden_code: std::env::var_os("HARBORTERM_VPN_HIDDEN_CODE").is_some(),
        time_limit: minutes.map(|minutes: u64| Duration::from_secs(60 * minutes)),
        web: match std::env::var("HARBORTERM_VPN_WEB").as_deref() {
            Ok("browser") => Some(WebSignIn::Browser),
            Ok("window") => Some(WebSignIn::Window),
            _ => None,
        },
        ports: ports.collect::<Result<_, Error>>()?,
        ..Rules::default()
    };
    let gateway = TestGateway::start(port, rules).await?;
    println!("{}\n{}", gateway.fingerprint(), gateway.port());
    let mut lines = BufReader::new(stdin()).lines();
    while lines.next_line().await?.is_some() {
        gateway.end_sessions();
    }
    std::future::pending().await
}
