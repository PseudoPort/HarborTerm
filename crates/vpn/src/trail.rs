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
    WantsCertificate,
    Form {
        texts: usize,
        passwords: usize,
        choices: usize,
        has_error: bool,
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
    steps: Vec<Step>,
    /// Only to see when it changes.
    server: String,
}

impl Trail {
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
        let count = |wanted: fn(&FieldKind) -> bool| {
            let kinds = form.fields.iter().map(|field| &field.kind);
            kinds.filter(|kind| wanted(kind)).count()
        };
        self.steps.push(Step::Form {
            texts: count(|kind| *kind == FieldKind::Text),
            passwords: count(|kind| *kind == FieldKind::Password),
            choices: count(|kind| matches!(kind, FieldKind::Choice(_))),
            has_error: form.error.is_some(),
        });
    }

    pub(crate) fn web_page(&mut self) {
        self.steps.push(Step::WebPage);
    }

    /// The likely cause, for the person. `None` when the library's own words
    /// say more.
    pub(crate) fn explain(&self, protocol: Protocol) -> Option<String> {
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
                "the gateway ended the sign-in after your answer, and OpenConnect does not pass \
                 its reason on. Check the user name, the password and the group. If they are \
                 right, ask your IT team whether your account may use this VPN with other \
                 programs than Cisco's own"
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
                name_of(protocol)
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
                name_of(protocol)
            ),
        })
    }

    /// One line for each step.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut lines = Vec::<String>::new();
        for step in &self.steps {
            match (step, lines.last_mut()) {
                (Step::Reply(_) | Step::Content(_), Some(line)) => {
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
            Self::WantsCertificate => f.write_str("The gateway asks for a client certificate"),
            Self::Form {
                texts,
                passwords,
                choices,
                has_error,
            } => {
                let error = if *has_error { ", with an error" } else { "" };
                write!(
                    f,
                    "Form: {texts} text, {passwords} password, {choices} choice{error}"
                )
            }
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
        let mut trail = Trail::default();
        for line in lines {
            match line.strip_prefix("! ") {
                Some(error) => trail.read_error(error),
                None => trail.read(line),
            }
        }
        trail
    }

    fn explain(trail: &Trail) -> String {
        trail.explain(Protocol::AnyConnect).unwrap_or_default()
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
        });
        assert_eq!(
            trail.lines(),
            [
                "POST /(another page), 302",
                "GET /(another page) on another server, 200, something else",
                "GET /remote/login",
                "Error: Unexpected 404 result from server",
                "Error: another error",
                "Form: 1 text, 1 password, 0 choice, with an error",
            ]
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
    fn other_errors_speak_for_themselves() {
        let trail = trail(&[
            "POST https://vpn.corp.test/",
            "! XML response has no \"auth\" node",
            "! Failed to open HTTPS connection to vpn.corp.test",
        ]);
        assert_eq!(trail.explain(Protocol::AnyConnect), None);
    }
}
