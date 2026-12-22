//! The web page where the people of a company sign in. A browser would refuse
//! the certificate of the test gateway, so the page has a port of its own,
//! without encryption.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::Arc;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::agreement::{ECDH_P256, EphemeralPrivateKey, UnparsedPublicKey, agree_ephemeral};
use ring::hkdf::{HKDF_SHA256, Salt};
use ring::rand::SystemRandom;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use crate::{Request, Shared, USER, WebSignIn, lock};

pub(crate) const TOKEN_COOKIE: &str = "acSamlv2Token";
/// What comes before the 65 bytes of a public key.
const KEY_START: [u8; 26] = [
    0x30, 0x59, 0x30, 0x13, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x08, 0x2a,
    0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07, 0x03, 0x42, 0x00,
];
const NONCE: [u8; 12] = [7; 12];

pub(crate) async fn serve(shared: Arc<Shared>, listener: TcpListener) {
    while let Ok((stream, address)) = listener.accept().await {
        let shared = shared.clone();
        tokio::spawn(async move {
            let here = stream.local_addr().unwrap_or(address);
            let mut stream = BufReader::new(stream);
            while let Ok(Some(request)) = Request::read(&mut stream).await {
                let answer = answer(&shared, here, &request);
                if stream.write_all(answer.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
    }
}

fn answer(shared: &Shared, here: SocketAddr, request: &Request) -> String {
    let mut words = request.line.split(' ');
    let (method, target) = (words.next(), words.next().unwrap_or_default());
    let (path, login) = target.split_once("?login=").unwrap_or((target, ""));
    match (method, path) {
        (Some("GET"), "/login") => page(login_form(login, "")),
        (Some("POST"), "/login") => {
            let rules = &shared.rules;
            let right = format!("user={USER}&password={}", rules.password);
            if request.body != right {
                return page(login_form(login, "<p>Wrong user name or password.</p>"));
            }
            let mut sign_in = lock(&shared.sign_in);
            let Some((token, key)) = sign_in.finish_web(login) else {
                return page("<p>This sign-in is too old.</p>".into());
            };
            match rules.web {
                Some(WebSignIn::Window) => redirect(
                    &format!("http://{here}/final"),
                    &format!("Set-Cookie: {TOKEN_COOKIE}={token}; Path=/; HttpOnly\r\n"),
                ),
                _ => {
                    let token = encrypt(&token, &key).unwrap_or_default();
                    let token = token.replace('+', "%2B").replace('/', "%2F");
                    let back = format!("http://{here}/done");
                    let to = format!("http://localhost:29786/api/sso/{token}?return={back}");
                    redirect(&to, "")
                }
            }
        }
        (Some("GET"), "/final" | "/done") => {
            page("<p>You are signed in. You can close this page.</p>".into())
        }
        _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".into(),
    }
}

fn login_form(login: &str, problem: &str) -> String {
    format!(
        "{problem}<form method=\"post\" action=\"/login?login={login}\">\
         <p><label>User name <input name=\"user\"></label></p>\
         <p><label>Password <input name=\"password\" type=\"password\"></label></p>\
         <button>Sign in</button></form>"
    )
}

fn page(content: String) -> String {
    let content = format!(
        "<!doctype html><title>Test company</title><h1>Sign in to the test company</h1>{content}"
    );
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
         Cache-Control: no-store\r\nContent-Length: {}\r\n\r\n{content}",
        content.len()
    )
}

fn redirect(to: &str, more: &str) -> String {
    format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\n{more}Content-Length: 0\r\n\r\n")
}

/// Only the program that has started the sign-in can read the token. `key` is
/// the public key that it has sent.
fn encrypt(token: &str, key: &str) -> Option<String> {
    let key = BASE64_STANDARD.decode(key).ok()?;
    let point = key.strip_prefix(&KEY_START)?;
    let random = SystemRandom::new();
    let ours = EphemeralPrivateKey::generate(&ECDH_P256, &random).ok()?;
    let our_key = ours.compute_public_key().ok()?;
    let theirs = UnparsedPublicKey::new(&ECDH_P256, point);
    let secret = agree_ephemeral(ours, &theirs, |shared| {
        let key = Salt::new(HKDF_SHA256, &[]).extract(shared);
        let key = key.expand(&[b"AC_ECIES"], &AES_256_GCM).ok()?;
        Some(LessSafeKey::new(UnboundKey::from(key)))
    });
    let mut text = token.as_bytes().to_vec();
    let nonce = Nonce::assume_unique_for_key(NONCE);
    let tag = secret
        .ok()??
        .seal_in_place_separate_tag(nonce, Aad::empty(), &mut text)
        .ok()?;

    let mut message = vec![0, 1];
    let key = [&KEY_START[..], our_key.as_ref()].concat();
    for (kind, part) in [
        (1, &key[..]),
        (2, &tag.as_ref()[..12]),
        (3, &text),
        (4, &NONCE),
    ] {
        message.extend([0, kind, 0, u8::try_from(part.len()).ok()?]);
        message.extend(part);
    }
    Some(BASE64_STANDARD.encode(message))
}

/// Where a browser ends up after a sign-in.
pub struct Landing {
    pub address: String,
    /// The name and the value.
    pub cookie: Option<(String, String)>,
}

/// Signs in on the page the way a person does it with a browser.
pub fn sign_in_like_a_browser(address: &str, password: &str) -> io::Result<Landing> {
    let wrong = || io::Error::other("an unexpected answer");
    let body = format!("user={USER}&password={password}");
    let answer = ask("POST", address, &body)?;
    let header = |name: &str| {
        let mut lines = answer.lines();
        let line = lines.find_map(|line| line.strip_prefix(name))?;
        Some(line.trim().to_owned())
    };
    let next = header("Location:").ok_or_else(wrong)?;
    let cookie = header("Set-Cookie:").and_then(|cookie| {
        let (name, value) = cookie.split(';').next()?.split_once('=')?;
        Some((name.to_owned(), value.to_owned()))
    });
    if cookie.is_none() {
        ask("GET", &next, "")?;
    }
    Ok(Landing {
        address: next,
        cookie,
    })
}

fn ask(method: &str, address: &str, body: &str) -> io::Result<String> {
    let rest = address.strip_prefix("http://").unwrap_or(address);
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let mut stream = TcpStream::connect(host)?;
    write!(
        stream,
        "{method} /{path} HTTP/1.1\r\nHost: {host}\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )?;
    // Every answer without a page ends with an empty line.
    let mut answer = Vec::new();
    let mut byte = [0];
    while !answer.ends_with(b"\r\n\r\n") && stream.read(&mut byte)? == 1 {
        answer.push(byte[0]);
    }
    Ok(String::from_utf8_lossy(&answer).into_owned())
}

pub(crate) async fn listen() -> io::Result<TcpListener> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await
}
