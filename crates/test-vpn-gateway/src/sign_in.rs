//! The questions before the tunnel. They are XML, and simple enough to read
//! without a parser.

use std::collections::HashSet;

use crate::{Rules, USER};

#[derive(Default)]
pub(crate) struct SignIn {
    /// Who has given the right password and still owes the code.
    half_done: HashSet<String>,
}

impl SignIn {
    /// Returns the next page and, when the sign-in is complete, the cookie of
    /// the new session.
    pub(crate) fn answer(&mut self, rules: &Rules, body: &str) -> (String, Option<String>) {
        if !body.contains("type=\"auth-reply\"") {
            return (password_form(rules, body, None), None);
        }
        if let Some(step) = text(body, "step") {
            // Every code works only once, also a wrong one.
            let known = self.half_done.remove(step);
            if known && text(body, "password") == rules.code.as_deref() {
                return done();
            }
            return (password_form(rules, body, Some("Wrong code.")), None);
        }
        let is_right = text(body, "username") == Some(USER)
            && text(body, "password") == Some(rules.password.as_str());
        if !is_right {
            return (password_form(rules, body, Some("Login failed.")), None);
        }
        if rules.code.is_none() {
            return done();
        }
        let step = random_text();
        self.half_done.insert(step.clone());
        (code_form(&step), None)
    }
}

fn random_text() -> String {
    format!("{:032x}", rand::random::<u128>())
}

/// The text of the first element with this name.
fn text<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let (_, rest) = xml.split_once(&format!("<{name}>"))?;
    let (text, _) = rest.split_once(&format!("</{name}>"))?;
    Some(text)
}

fn page(kind: &str, content: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <config-auth client=\"vpn\" type=\"{kind}\">{content}</config-auth>"
    )
}

fn password_form(rules: &Rules, body: &str, error: Option<&str>) -> String {
    let mut groups = String::new();
    if !rules.groups.is_empty() {
        let chosen = text(body, "group-select");
        let options = rules.groups.iter().map(|group| {
            let selected = if chosen == Some(group.as_str()) {
                " selected=\"true\""
            } else {
                ""
            };
            format!("<option value=\"{group}\"{selected}>{group}</option>")
        });
        groups = format!(
            "<select name=\"group_list\" label=\"GROUP:\">{}</select>",
            options.collect::<String>()
        );
    }
    let error = error.map(|error| format!("<error id=\"13\">{error}</error>"));
    page(
        "auth-request",
        &format!(
            "<auth id=\"main\"><title>Login</title>\
             <message>Please enter your username and password.</message>{}\
             <form method=\"post\" action=\"/\">\
             <input type=\"text\" name=\"username\" label=\"Username:\"/>\
             <input type=\"password\" name=\"password\" label=\"Password:\"/>\
             {groups}</form></auth>",
            error.unwrap_or_default()
        ),
    )
}

fn code_form(step: &str) -> String {
    page(
        "auth-request",
        &format!(
            "<opaque is-for=\"sg\"><step>{step}</step></opaque>\
             <auth id=\"challenge\"><title>Login</title>\
             <message>Enter the code from your phone.</message>\
             <form method=\"post\" action=\"/\">\
             <input type=\"password\" name=\"answer\" label=\"Code:\"/>\
             </form></auth>"
        ),
    )
}

fn done() -> (String, Option<String>) {
    let cookie = random_text();
    let answer = page(
        "complete",
        &format!(
            "<session-id>1</session-id><session-token>{cookie}</session-token>\
             <auth id=\"success\"><message id=\"0\"></message></auth>"
        ),
    );
    (answer, Some(cookie))
}
