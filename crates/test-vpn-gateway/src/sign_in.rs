//! The questions before the tunnel. They are XML, and simple enough to read
//! without a parser.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;

use crate::web::TOKEN_COOKIE;
use crate::{Rules, USER, WebSignIn};

pub(crate) struct SignIn {
    /// Who has given the right password and still owes the code.
    half_done: HashSet<String>,
    /// The sign-ins that wait for the web page, with the public key of the
    /// program behind each.
    on_the_web: HashMap<String, String>,
    /// What the web page has given out. Each one works once.
    tokens: HashSet<String>,
    web: SocketAddr,
}

impl SignIn {
    pub(crate) fn new(web: SocketAddr) -> Self {
        Self {
            half_done: HashSet::new(),
            on_the_web: HashMap::new(),
            tokens: HashSet::new(),
            web,
        }
    }

    /// The right password was given on the web page. Returns the token for the
    /// program, and its public key.
    pub(crate) fn finish_web(&mut self, login: &str) -> Option<(String, String)> {
        let key = self.on_the_web.remove(login)?;
        let token = random_text();
        self.tokens.insert(token.clone());
        Some((token, key))
    }

    /// Returns the next page and, when the sign-in is complete, the cookie of
    /// the new session.
    pub(crate) fn answer(
        &mut self,
        rules: &Rules,
        body: &str,
        key: &str,
    ) -> (String, Option<String>) {
        if let Some(web) = rules.web {
            let error = match text(body, "sso-token") {
                Some(token) if self.tokens.remove(token) => return done(),
                Some(_) => Some("Single sign-on failed."),
                None => None,
            };
            let login = random_text();
            self.on_the_web.insert(login.clone(), key.to_owned());
            return (web_form(rules, body, web, self.web, &login, error), None);
        }
        if !body.contains("type=\"auth-reply\"") {
            return (password_form(rules, body, None), None);
        }
        if let Some(step) = text(body, "step") {
            // Every code works only once, also a wrong one.
            let known = self.half_done.remove(step);
            let name = if rules.has_hidden_code {
                "challenge_code"
            } else {
                "password"
            };
            if known && text(body, name) == rules.code.as_deref() {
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
        (code_form(rules, &step), None)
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

pub(crate) fn page(kind: &str, content: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <config-auth client=\"vpn\" type=\"{kind}\">{content}</config-auth>"
    )
}

/// The list of groups, if there is more than one.
fn group_list(rules: &Rules, body: &str) -> String {
    if rules.groups.is_empty() {
        return String::new();
    }
    let chosen = text(body, "group-select").or(rules.usual_group.as_deref());
    let options = rules.groups.iter().map(|group| {
        let selected = if chosen == Some(group.as_str()) {
            " selected=\"true\""
        } else {
            ""
        };
        format!("<option value=\"{group}\"{selected}>{group}</option>")
    });
    format!(
        "<select name=\"group_list\" label=\"GROUP:\">{}</select>",
        options.collect::<String>()
    )
}

fn web_form(
    rules: &Rules,
    body: &str,
    mode: WebSignIn,
    web: SocketAddr,
    login: &str,
    error: Option<&str>,
) -> String {
    let mode = match mode {
        WebSignIn::Browser => "<sso-v2-browser-mode>external</sso-v2-browser-mode>",
        WebSignIn::Window => "",
    };
    let error = error.map(|error| format!("<error id=\"13\">{error}</error>"));
    page(
        "auth-request",
        &format!(
            "<auth id=\"main\"><title>Login</title>\
             <message>Please complete the authentication process in the login window.</message>{}\
             <sso-v2-login>http://{web}/login?login={login}</sso-v2-login>\
             <sso-v2-login-final>http://{web}/final</sso-v2-login-final>\
             <sso-v2-token-cookie-name>{TOKEN_COOKIE}</sso-v2-token-cookie-name>\
             <sso-v2-error-cookie-name>acSamlv2Error</sso-v2-error-cookie-name>{mode}\
             <form method=\"post\" action=\"/\"><input type=\"sso\" name=\"sso-token\"/>\
             {}</form></auth>",
            error.unwrap_or_default(),
            group_list(rules, body)
        ),
    )
}

fn password_form(rules: &Rules, body: &str, error: Option<&str>) -> String {
    let groups = group_list(rules, body);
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

fn code_form(rules: &Rules, step: &str) -> String {
    let field = if rules.has_hidden_code {
        "<input type=\"hidden\" name=\"challenge_code\" value=\"0\"/>"
    } else {
        "<input type=\"password\" name=\"answer\" label=\"Code:\"/>"
    };
    page(
        "auth-request",
        &format!(
            "<opaque is-for=\"sg\"><step>{step}</step></opaque>\
             <auth id=\"challenge\"><title>Login</title>\
             <message>Enter the code from your phone.</message>\
             <form method=\"post\" action=\"/\">{field}</form></auth>"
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
