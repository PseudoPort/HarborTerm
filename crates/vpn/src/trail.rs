//! What a gateway did during a sign-in, step by step.
//!
//! OpenConnect tells it only in its log, and with the same few words for very
//! different replies. The person may want to show the steps to somebody else,
//! so nothing here names the gateway or the person: a step has no address, no
//! page that we do not know, and nothing from a form but the number of fields.

use std::fmt;

use harborterm_core::Protocol;

use crate::{FieldKind, Form};

const NO_FORM: &str = "XML response has no \"auth\" node";
/// Our own patch of the library adds these two.
const PART: &str = "Reply without a form: ";
const SAID: &str = "Server reported an error: ";

/// Pages that give away what kind of gateway it is. The names of other pages
/// can have the name of a company in them.
const PAGES: [(&str, &str); 10] = [
    ("dana-na/", "Pulse Secure"),
    ("remote/login", "Fortinet"),
    ("my.policy", "F5"),
    ("vdesk/", "F5"),
    ("global-protect/", "GlobalProtect"),
    ("ssl-vpn/", "GlobalProtect"),
    ("prx/", "Array"),
    ("+CSCOE+/", CISCO),
    ("+webvpn+/", CISCO),
    ("+vpn+/", CISCO),
];
const CISCO: &str = "Cisco AnyConnect";

/// The usual words of a refusal, and what the person can do. Other words stay
/// out of the steps, because a company can write its own.
const REFUSALS: [(&str, &str); 7] = [
    (
        "access criteria",
        "It checks the computer before it lets somebody in, and HarborTerm has no such check. Ask \
         your IT team whether you may use other programs than Cisco's own",
    ),
    ("unauthorized connection mechanism", NOT_THIS_PROGRAM),
    ("not authorized for anyconnect", NOT_THIS_PROGRAM),
    ("anyconnect is not enabled", NOT_THIS_PROGRAM),
    ("certificate validation failure", NO_CERTIFICATE),
    ("login failed", CHECK_THE_ANSWER),
    ("login denied", CHECK_THE_ANSWER),
];
const NOT_THIS_PROGRAM: &str = "Your account or group may not use this kind of VPN. Try another \
    group, or ask your IT team";
const NO_CERTIFICATE: &str = "It wants a certificate that belongs to you or to this computer, and \
    HarborTerm can not send one yet";
const CHECK_THE_ANSWER: &str = "Check the user name, the password and the group. Some gateways \
    also want a code from your phone, and a few wrong tries can lock your account";

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Request {
        method: &'static str,
        page: Page,
        /// The gateway has sent us on to another server.
        is_elsewhere: bool,
    },
    Reply(u16),
    Content(&'static str),
    /// A part of a reply that has no form, and its number.
    Part(&'static str, Option<u32>),
    WantsCertificate,
    /// It wants to run a program of Cisco on this computer.
    WantsScan,
    Form {
        texts: usize,
        passwords: usize,
        /// How many there are to pick from.
        choices: Vec<usize>,
        /// `Some(None)` when we do not know the words.
        error: Option<Option<&'static str>>,
    },
    Group {
        is_usual: bool,
    },
    WebPage,
    Problem(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Page {
    Start,
    Known(&'static str),
    Other,
}

#[derive(Default)]
pub(crate) struct Trail {
    title: String,
    protocol: Protocol,
    steps: Vec<Step>,
    /// Why the gateway has ended the sign-in, in its own words.
    said: Option<String>,
    /// Only to see when it changes.
    server: String,
}

impl Trail {
    pub(crate) fn new(version: &str, protocol: Protocol) -> Self {
        let name = crate::protocol_name(protocol).to_string_lossy();
        Self {
            title: format!("OpenConnect {version}, {name}"),
            protocol,
            ..Self::default()
        }
    }

    /// Reads one line of the library's log.
    pub(crate) fn read(&mut self, message: &str) {
        let step = if let Some((method, address)) = request(message) {
            let (server, page) = address.split_once('/').unwrap_or((address, ""));
            let is_elsewhere = !self.server.is_empty() && self.server != server;
            server.clone_into(&mut self.server);
            Step::Request {
                method,
                page: Page::find(page),
                is_elsewhere,
            }
        } else if let Some((_, reply)) = message.split_once("HTTP/1.") {
            let status = reply.split_whitespace().nth(1);
            let Some(status) = status.and_then(|status| status.parse().ok()) else {
                return;
            };
            Step::Reply(status)
        } else if let Some(content) = header(message, "Content-Type") {
            Step::Content(match content.split(';').next().unwrap_or_default().trim() {
                "text/html" => "text/html",
                "text/xml" | "application/xml" => "text/xml",
                _ => "something else",
            })
        } else if let Some(part) = message.strip_prefix(PART) {
            let (name, number) = part.split_once(' ').unwrap_or((part, ""));
            let known = [
                "error",
                "message",
                "opaque",
                "config",
                "session-id",
                "session-token",
                "host-scan",
                "html",
            ];
            let known = known.into_iter().find(|known| *known == name);
            Step::Part(
                known.unwrap_or("something else"),
                number.trim().parse().ok(),
            )
        } else if message.starts_with("Server requested SSL client certificate") {
            Step::WantsCertificate
        } else {
            return;
        };
        self.steps.push(step);
    }

    /// An error of the library. It can name the gateway, so only the ones that
    /// we know stay as they are.
    pub(crate) fn read_error(&mut self, message: &str) {
        if let Some(said) = message.strip_prefix(SAID) {
            let said = said.split_whitespace().collect::<Vec<_>>().join(" ");
            self.steps.push(Step::Problem(match find_refusal(&said) {
                Some((words, _)) => format!("the gateway says \"{words}\""),
                None => "the gateway says something that only the app shows".into(),
            }));
            self.said = Some(said.trim_end_matches('.').to_owned());
            return;
        }
        if message.contains("CSD hostscan") || message.contains("Cisco Secure Desktop") {
            return self.steps.push(Step::WantsScan);
        }
        let is_known = message == NO_FORM
            || message == "Unexpected empty response body from server"
            || message == "SSL certificate authentication failed"
            || message.starts_with("Unexpected ") && message.ends_with(" result from server");
        self.steps.push(Step::Problem(if is_known {
            message.to_owned()
        } else {
            "another error".to_owned()
        }));
    }

    pub(crate) fn form(&mut self, form: &Form) {
        let count = |wanted: FieldKind| {
            let kinds = form.fields.iter().map(|field| &field.kind);
            kinds.filter(|kind| **kind == wanted).count()
        };
        let choices = form.fields.iter().filter_map(|field| match &field.kind {
            FieldKind::Choice(choices) => Some(choices.len()),
            _ => None,
        });
        let error = form.error.as_deref();
        self.steps.push(Step::Form {
            texts: count(FieldKind::Text),
            passwords: count(FieldKind::Password),
            choices: choices.collect(),
            error: error.map(|error| find_refusal(error).map(|(words, _)| words)),
        });
    }

    /// The person has picked a group.
    pub(crate) fn group(&mut self, is_usual: bool) {
        self.steps.push(Step::Group { is_usual });
    }

    pub(crate) fn web_page(&mut self) {
        self.steps.push(Step::WebPage);
    }

    /// The likely cause, for the person. `None` when the library's own words
    /// say more.
    pub(crate) fn explain(&self) -> Option<String> {
        if let Some(said) = &self.said {
            return Some(match find_refusal(said) {
                Some((_, advice)) => format!("the gateway says \"{said}\". {advice}"),
                None => format!("the gateway says \"{said}\""),
            });
        }
        if self.steps.contains(&Step::WantsScan) {
            return Some(
                "the gateway wants to check this computer with a program of Cisco, and HarborTerm \
                 does not run it. Ask your IT team whether you may use other programs than Cisco's \
                 own"
                .into(),
            );
        }
        let last = self.steps.iter().rev().find_map(|step| match step {
            Step::Problem(problem) => Some(problem.as_str()),
            _ => None,
        });
        // Many gateways ask for a certificate, and then are happy with a password.
        let question = self.steps.iter().rev().find(|step| {
            matches!(
                step,
                Step::WantsCertificate | Step::Form { .. } | Step::WebPage
            )
        });
        let wants_certificate = question == Some(&Step::WantsCertificate);
        // The library has no words of its own for a missing certificate.
        if wants_certificate && last.is_none_or(|last| last == NO_FORM) {
            return Some(
                "the gateway asks for a certificate that belongs to you or to this computer, \
                 and HarborTerm can not send one yet"
                    .into(),
            );
        }
        if last != Some(NO_FORM) {
            return None;
        }
        if question.is_some() {
            return Some(
                "the gateway ended the sign-in after your answer, and HarborTerm got no reason. \
                 Check the user name, the password and the group. If they are right, ask your IT \
                 team whether your account may use this VPN with other programs than Cisco's own"
                    .into(),
            );
        }
        let kind = self.steps.iter().rev().find_map(|step| match step {
            Step::Request {
                page: Page::Known(page),
                ..
            } => PAGES.iter().find(|(start, _)| start == page),
            _ => None,
        });
        if let Some((_, name)) = kind.filter(|(_, name)| *name != CISCO) {
            return Some(format!(
                "this looks like a VPN of the type {name}, not {}. Change the type and try again",
                name_of(self.protocol)
            ));
        }
        let refused = self.steps.iter().find_map(|step| match step {
            Step::Reply(status @ 400..) => Some(status),
            _ => None,
        });
        Some(match refused {
            Some(status) => format!(
                "the gateway refuses the sign-in of this program with the error {status}. Check \
                 the address, and ask your IT team whether it lets in other programs than Cisco's \
                 own"
            ),
            None => format!(
                "the server at this address answers, but not with a sign-in for {}. Check the \
                 type and the address. Some gateways need a path in the address, such as \
                 vpn.example.com/staff, and your IT team knows it",
                name_of(self.protocol)
            ),
        })
    }

    /// One line for each step.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = vec![self.title.clone()];
        for step in &self.steps {
            match (step, lines.last_mut()) {
                (Step::Reply(_) | Step::Content(_) | Step::Part(..), Some(line)) => {
                    line.push_str(", ");
                    line.push_str(&step.to_string());
                }
                _ => lines.push(step.to_string()),
            }
        }
        lines
    }
}

impl Page {
    fn find(page: &str) -> Self {
        let known = PAGES.iter().find(|(start, _)| page.starts_with(start));
        match known {
            Some((start, _)) => Self::Known(start),
            None if page.is_empty() => Self::Start,
            None => Self::Other,
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Request {
                method,
                page,
                is_elsewhere,
            } => {
                let page = match page {
                    Page::Start => "/",
                    Page::Known(page) => &format!("/{page}"),
                    Page::Other => "/(another page)",
                };
                let place = if *is_elsewhere {
                    " on another server"
                } else {
                    ""
                };
                write!(f, "{method} {page}{place}")
            }
            Self::Reply(status) => write!(f, "{status}"),
            Self::Content(content) => f.write_str(content),
            Self::Part(name, None) => write!(f, "<{name}>"),
            Self::Part(name, Some(number)) => write!(f, "<{name} {number}>"),
            Self::WantsCertificate => f.write_str("The gateway asks for a client certificate"),
            Self::WantsScan => f.write_str("The gateway asks for a check of this computer"),
            Self::Form {
                texts,
                passwords,
                choices,
                error,
            } => {
                write!(f, "Form: {texts} text, {passwords} password")?;
                for count in choices {
                    write!(f, ", 1 of {count} to pick")?;
                }
                match error {
                    Some(Some(words)) => write!(f, ", with the error \"{words}\""),
                    Some(None) => f.write_str(", with an error"),
                    None => Ok(()),
                }
            }
            Self::Group { is_usual: true } => f.write_str("The usual group of the gateway"),
            Self::Group { is_usual: false } => f.write_str("Another group than the usual one"),
            Self::WebPage => f.write_str("Sign-in on a web page"),
            Self::Problem(problem) => write!(f, "Error: {problem}"),
        }
    }
}

/// The method and what comes after `https://`.
fn request(message: &str) -> Option<(&'static str, &str)> {
    ["GET", "POST"].into_iter().find_map(|method| {
        let address = message.strip_prefix(method)?.strip_prefix(" https://")?;
        Some((method, address))
    })
}

fn find_refusal(said: &str) -> Option<(&'static str, &'static str)> {
    let said = said.to_lowercase();
    REFUSALS.into_iter().find(|(words, _)| said.contains(words))
}

fn header<'a>(message: &'a str, name: &str) -> Option<&'a str> {
    let (found, value) = message.split_once(": ")?;
    found.eq_ignore_ascii_case(name).then_some(value)
}

fn name_of(protocol: Protocol) -> &'static str {
    match protocol {
        Protocol::AnyConnect => CISCO,
        Protocol::GlobalProtect => "GlobalProtect",
        Protocol::Fortinet => "Fortinet",
        Protocol::Pulse => "Pulse Secure",
        Protocol::Juniper => "Juniper",
        Protocol::F5 => "F5",
        Protocol::Array => "Array",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Field;

    fn trail(lines: &[&str]) -> Trail {
        let mut trail = Trail::new("v9.21", Protocol::AnyConnect);
        for line in lines {
            match line.strip_prefix("! ") {
                Some(error) => trail.read_error(error),
                None => trail.read(line),
            }
        }
        trail
    }

    fn explain(trail: &Trail) -> String {
        trail.explain().unwrap_or_default()
    }

    #[test]
    fn a_page_of_another_maker_is_a_wrong_type() {
        for (page, name) in [
            ("remote/login?lang=en", "Fortinet"),
            ("dana-na/auth/url_default/welcome.cgi", "Pulse Secure"),
            ("my.policy", "F5"),
            ("global-protect/login.esp", "GlobalProtect"),
        ] {
            let page = format!("GET https://vpn.corp.test/{page}");
            let trail = trail(&[
                "POST https://vpn.corp.test/",
                "Got HTTP response: HTTP/1.1 302 Found",
                &page,
                "Got HTTP response: HTTP/1.1 200 OK",
                "! XML response has no \"auth\" node",
            ]);
            let reason = explain(&trail);
            assert!(reason.contains(name), "{reason}");
            assert!(reason.contains("Change the type"), "{reason}");
        }
    }

    #[test]
    fn the_steps_name_neither_the_gateway_nor_the_person() {
        let mut trail = trail(&[
            "POST https://vpn.corp.test:8443/staff",
            "Failed to reconnect to host vpn.corp.test: Broken pipe",
            "Got HTTP response: HTTP/1.1 302 Moved to gate2.corp.test",
            "Set-Cookie: session=c0rp",
            "Location: https://gate2.corp.test/corp?user=tester",
            "GET https://gate2.corp.test/corp?user=tester",
            "Got HTTP response: HTTP/1.1 200 OK",
            "Content-Type: text/corp; charset=corp",
            "GET https://gate2.corp.test/remote/login?realm=corp",
            "! Unexpected 404 result from server",
            "! Failed to open HTTPS connection to gate2.corp.test",
            "Reply without a form: corp 7",
            "Reply without a form: error 15",
            "! Server reported an error: tester, call Corp at 555",
        ]);
        let field = |kind| Field {
            name: "corp".into(),
            label: "Password for tester at corp:".into(),
            kind,
        };
        trail.form(&Form {
            banner: Some("Welcome to corp".into()),
            message: Some("Hello tester".into()),
            error: Some("tester may not".into()),
            fields: vec![field(FieldKind::Text), field(FieldKind::Password)],
            steps: Vec::new(),
        });
        assert_eq!(
            trail.lines(),
            [
                "OpenConnect v9.21, anyconnect",
                "POST /(another page), 302",
                "GET /(another page) on another server, 200, something else",
                "GET /remote/login",
                "Error: Unexpected 404 result from server",
                "Error: another error, <something else 7>, <error 15>",
                "Error: the gateway says something that only the app shows",
                "Form: 1 text, 1 password, with an error",
            ]
        );
        // The person sees it, but does not copy it.
        assert_eq!(
            explain(&trail),
            "the gateway says \"tester, call Corp at 555\""
        );
    }

    #[test]
    fn a_certificate_only_matters_when_no_password_came_after_it() {
        let wants = "Server requested SSL client certificate; none was configured";
        let mut trail = trail(&["POST https://vpn.corp.test/", wants]);
        assert!(explain(&trail).contains("certificate"));
        trail.form(&Form::default());
        trail.read_error(NO_FORM);
        assert!(explain(&trail).contains("after your answer"));
        trail.read(wants);
        assert!(explain(&trail).contains("certificate"));
    }

    #[test]
    fn the_words_of_the_gateway_come_with_advice() {
        for (said, words, advice) in [
            ("Login failed.", "login failed", "a code from your phone"),
            (
                "Login denied.  Your environment does not meet the access criteria defined by \
                 your administrator.",
                "access criteria",
                "checks the computer",
            ),
            (
                "Login denied, unauthorized connection mechanism, contact your administrator.",
                "unauthorized connection mechanism",
                "Try another group",
            ),
        ] {
            let said = format!("! {SAID}{said}");
            let trail = trail(&[&said, "! XML response has no \"auth\" node"]);
            assert!(explain(&trail).contains(advice), "{}", explain(&trail));
            let steps = trail.lines();
            assert_eq!(steps[1], format!("Error: the gateway says \"{words}\""));
        }
    }

    #[test]
    fn other_errors_speak_for_themselves() {
        let trail = trail(&[
            "POST https://vpn.corp.test/",
            "! XML response has no \"auth\" node",
            "! Failed to open HTTPS connection to vpn.corp.test",
        ]);
        assert_eq!(trail.explain(), None);
    }
}
