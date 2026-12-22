//! Reads what a person types into the address field.
//!
//! Three forms work: `user@host:port`, `ssh://user@host:port`, and a whole
//! `ssh` command such as `ssh -p 2222 -J bastion deploy@web-01`.

use std::fmt;
use std::net::Ipv6Addr;

use serde::Serialize;
use thiserror::Error;

pub const DEFAULT_SSH_PORT: u16 = 22;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostAddress {
    pub user: Option<String>,
    /// A name or an IP address, without the brackets that IPv6 needs in text.
    pub host: String,
    pub port: u16,
    /// Path to a private key, from `-i`.
    pub identity_file: Option<String>,
    /// Hosts to pass through first, in order, from `-J`.
    pub jump_hosts: Vec<Hop>,
}

/// One jump host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hop {
    pub user: Option<String>,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AddressError {
    #[error("Type an address first.")]
    Empty,
    #[error("There is no host in this address.")]
    MissingHost,
    #[error("There is nothing before the @ sign.")]
    MissingUser,
    #[error("\"{0}\" is not a host name or an IP address.")]
    BadHost(String),
    #[error("\"{0}\" is not a port. Use a number from 1 to 65535.")]
    BadPort(String),
    #[error("The option {0} needs a value after it.")]
    MissingValue(String),
    #[error("The option {0} is not supported here.")]
    UnsupportedOption(String),
    #[error("A quote is not closed.")]
    OpenQuote,
    #[error("This command also runs \"{0}\" on the server. Leave that part out.")]
    RemoteCommand(String),
}

impl HostAddress {
    pub fn parse(input: &str) -> Result<Self, AddressError> {
        let input = input.trim();
        if input.is_empty() {
            return Err(AddressError::Empty);
        }
        match input.split_once(char::is_whitespace) {
            Some((program, rest)) if is_ssh_program(program) => parse_command(rest),
            _ => Ok(parse_hop(input)?.into()),
        }
    }
}

impl From<Hop> for HostAddress {
    fn from(hop: Hop) -> Self {
        Self {
            user: hop.user,
            host: hop.host,
            port: hop.port,
            identity_file: None,
            jump_hosts: Vec::new(),
        }
    }
}

fn is_ssh_program(word: &str) -> bool {
    word.eq_ignore_ascii_case("ssh") || word.eq_ignore_ascii_case("ssh.exe")
}

fn parse_command(rest: &str) -> Result<HostAddress, AddressError> {
    let mut words = split_words(rest)?.into_iter();
    let mut target: Option<Hop> = None;
    let mut port = None;
    let mut user = None;
    let mut identity_file = None;
    let mut jump_hosts = Vec::new();

    while let Some(word) = words.next() {
        let Some(option) = word.strip_prefix('-').filter(|o| !o.is_empty()) else {
            if target.is_some() {
                return Err(AddressError::RemoteCommand(word));
            }
            target = Some(parse_hop(&word)?);
            continue;
        };

        let mut letters = option.chars();
        while let Some(letter) = letters.next() {
            match letter {
                // These change how a one-off command behaves, not where it goes.
                '4' | '6' | 'A' | 'C' | 'q' | 't' | 'T' | 'v' => {}
                'p' | 'l' | 'i' | 'J' => {
                    // The value is the rest of this word, or the next word.
                    let attached = letters.as_str();
                    let value = if attached.is_empty() {
                        words
                            .next()
                            .ok_or_else(|| AddressError::MissingValue(format!("-{letter}")))?
                    } else {
                        attached.to_owned()
                    };
                    match letter {
                        'p' => port = Some(parse_port(&value)?),
                        'l' => user = Some(value),
                        'i' => identity_file = Some(value),
                        _ => jump_hosts = parse_jump_hosts(&value)?,
                    }
                    break;
                }
                other => return Err(AddressError::UnsupportedOption(format!("-{other}"))),
            }
        }
    }

    let target = target.ok_or(AddressError::MissingHost)?;
    Ok(HostAddress {
        user: target.user.or(user),
        host: target.host,
        port: port.unwrap_or(target.port),
        identity_file,
        jump_hosts,
    })
}

/// Reads a list such as `jump@bastion,gate:2222`. Nothing gives an empty list.
pub fn parse_jump_hosts(text: &str) -> Result<Vec<Hop>, AddressError> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    text.split(',').map(parse_hop).collect()
}

/// Writes `user@host:port`, in the form that we can also read.
impl fmt::Display for Hop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(user) = &self.user {
            write!(f, "{user}@")?;
        }
        if self.host.contains(':') {
            write!(f, "[{}]", self.host)?;
        } else {
            f.write_str(&self.host)?;
        }
        if self.port != DEFAULT_SSH_PORT {
            write!(f, ":{}", self.port)?;
        }
        Ok(())
    }
}

/// Reads `user@host:port`, with or without `ssh://` in front.
fn parse_hop(text: &str) -> Result<Hop, AddressError> {
    let text = text.trim();
    let text = match text.get(..6) {
        Some(scheme) if scheme.eq_ignore_ascii_case("ssh://") => text[6..].trim_end_matches('/'),
        _ => text,
    };

    // A user name may hold an @ sign, a host name may not, so the last one counts.
    let (user, rest) = match text.rsplit_once('@') {
        Some(("", _)) => return Err(AddressError::MissingUser),
        Some((user, rest)) => (Some(user.to_owned()), rest),
        None => (None, text),
    };

    let (host, port) = split_port(rest)?;
    if host.is_empty() {
        return Err(AddressError::MissingHost);
    }
    if !is_host(host) {
        return Err(AddressError::BadHost(host.to_owned()));
    }
    Ok(Hop {
        user,
        host: host.to_ascii_lowercase(),
        port,
    })
}

fn split_port(text: &str) -> Result<(&str, u16), AddressError> {
    if let Some(inner) = text.strip_prefix('[') {
        let (host, after) = inner
            .split_once(']')
            .ok_or_else(|| AddressError::BadHost(text.to_owned()))?;
        if host.parse::<Ipv6Addr>().is_err() {
            return Err(AddressError::BadHost(host.to_owned()));
        }
        return match after.strip_prefix(':') {
            Some(port) => Ok((host, parse_port(port)?)),
            None if after.is_empty() => Ok((host, DEFAULT_SSH_PORT)),
            None => Err(AddressError::BadHost(text.to_owned())),
        };
    }
    // Without brackets, more than one colon can only be a bare IPv6 address.
    if text.parse::<Ipv6Addr>().is_ok() {
        return Ok((text, DEFAULT_SSH_PORT));
    }
    match text.split_once(':') {
        Some((host, port)) => Ok((host, parse_port(port)?)),
        None => Ok((text, DEFAULT_SSH_PORT)),
    }
}

fn parse_port(text: &str) -> Result<u16, AddressError> {
    match text.parse::<u16>() {
        Ok(port) if port != 0 => Ok(port),
        _ => Err(AddressError::BadPort(text.to_owned())),
    }
}

/// Accepts a host name or an IP address.
pub fn check_name(name: &str) -> Result<(), AddressError> {
    match name {
        "" => Err(AddressError::MissingHost),
        name if is_host(name) => Ok(()),
        name => Err(AddressError::BadHost(name.to_owned())),
    }
}

fn is_host(host: &str) -> bool {
    if host.parse::<Ipv6Addr>().is_ok() {
        return true;
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        })
}

/// Splits a command into words. Quotes group words; a backslash stays as it is,
/// because Windows paths are full of them.
fn split_words(text: &str) -> Result<Vec<String>, AddressError> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in text.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err(AddressError::OpenQuote);
    }
    words.extend(word);
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(input: &str) -> HostAddress {
        HostAddress::parse(input).unwrap_or_else(|e| panic!("{input:?} failed: {e}"))
    }

    fn err(input: &str) -> AddressError {
        match HostAddress::parse(input) {
            Ok(address) => panic!("{input:?} was accepted as {address:?}"),
            Err(error) => error,
        }
    }

    #[test]
    fn plain_addresses() {
        let a = ok("  deploy@Web-02.Example.net:2222 ");
        assert_eq!(a.user.as_deref(), Some("deploy"));
        assert_eq!(a.host, "web-02.example.net");
        assert_eq!(a.port, 2222);

        let b = ok("203.0.113.20");
        assert_eq!((b.user, b.port), (None, 22));

        // Some company sign-ins look like an email address.
        let c = ok("ops@corp.example@bastion");
        assert_eq!(c.user.as_deref(), Some("ops@corp.example"));
        assert_eq!(c.host, "bastion");

        // An access gateway takes the real target as a part of the user name.
        let d = ok("12345@root@192.0.2.10@gate.corp.example");
        assert_eq!(d.user.as_deref(), Some("12345@root@192.0.2.10"));
        assert_eq!((d.host.as_str(), d.port), ("gate.corp.example", 22));
    }

    #[test]
    fn ipv6_with_and_without_brackets() {
        assert_eq!(ok("root@[2001:db8::1]:2200").port, 2200);
        assert_eq!(ok("root@[2001:db8::1]").host, "2001:db8::1");
        assert_eq!(ok("2001:db8::1").port, 22);
        assert!(matches!(err("[2001:db8::1"), AddressError::BadHost(_)));
        assert!(matches!(err("[web-01]:22"), AddressError::BadHost(_)));
    }

    #[test]
    fn ssh_links() {
        let a = ok("ssh://deploy@web-01:2222/");
        assert_eq!((a.host.as_str(), a.port), ("web-01", 2222));
    }

    #[test]
    fn whole_commands() {
        let a = ok("ssh -p 2222 -i ~/.ssh/id_work -J jump@bastion:22,gate deploy@web-01");
        assert_eq!(a.user.as_deref(), Some("deploy"));
        assert_eq!(a.port, 2222);
        assert_eq!(a.identity_file.as_deref(), Some("~/.ssh/id_work"));
        assert_eq!(a.jump_hosts.len(), 2);
        assert_eq!(a.jump_hosts[0].user.as_deref(), Some("jump"));
        assert_eq!(a.jump_hosts[1].host, "gate");

        // Options after the host, joined values and joined flags.
        let b = ok("ssh web-01 -lroot -Ap2200");
        assert_eq!((b.user.as_deref(), b.port), (Some("root"), 2200));

        let c = ok(r#"ssh.exe -i "C:\My Keys\work" web-01"#);
        assert_eq!(c.identity_file.as_deref(), Some(r"C:\My Keys\work"));
    }

    #[test]
    fn hops_can_be_written_and_read_again() {
        for text in [
            "web-01",
            "deploy@web-01:2222",
            "12345@root@192.0.2.10@gate.corp.example",
            "root@[2001:db8::1]:2200",
            "[2001:db8::1]",
        ] {
            assert_eq!(parse_hop(text).unwrap().to_string(), text);
        }
        assert_eq!(
            parse_jump_hosts("jump@bastion, gate:2222").unwrap().len(),
            2
        );
        assert_eq!(parse_jump_hosts(" "), Ok(Vec::new()));
        assert_eq!(parse_jump_hosts("a,,b"), Err(AddressError::MissingHost));
    }

    #[test]
    fn a_user_in_the_address_beats_the_option() {
        assert_eq!(
            ok("ssh -l root deploy@web-01").user.as_deref(),
            Some("deploy")
        );
    }

    #[test]
    fn a_host_may_be_called_ssh() {
        assert_eq!(ok("ssh").host, "ssh");
        assert_eq!(ok("root@ssh").host, "ssh");
    }

    #[test]
    fn mistakes_get_a_clear_answer() {
        assert_eq!(err("   "), AddressError::Empty);
        assert_eq!(err("@web-01"), AddressError::MissingUser);
        assert_eq!(err("root@"), AddressError::MissingHost);
        assert_eq!(err("web-01:0"), AddressError::BadPort("0".into()));
        assert_eq!(err("web-01:70000"), AddressError::BadPort("70000".into()));
        assert_eq!(err("web 01"), AddressError::BadHost("web 01".into()));
        assert_eq!(
            err("-oProxyCommand=x"),
            AddressError::BadHost("-oProxyCommand=x".into())
        );
        assert_eq!(err("ssh -p"), AddressError::MissingValue("-p".into()));
        assert_eq!(err("ssh -p 22"), AddressError::MissingHost);
        assert_eq!(
            err("ssh -o X=y web"),
            AddressError::UnsupportedOption("-o".into())
        );
        assert_eq!(
            err("ssh web uptime"),
            AddressError::RemoteCommand("uptime".into())
        );
        assert_eq!(err("ssh -i \"a web"), AddressError::OpenQuote);
    }
}
