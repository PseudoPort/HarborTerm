//! The web pages where people sign in to a VPN. They come from the gateway, so
//! they get nothing from the app: no commands, no files, no other windows.

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::Duration;

use harborterm_vpn::{Secret, SignInWindow, WebPage, WindowClosed};
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::{AppHandle, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

/// Shows a web page to the person. A test has a person of its own.
pub trait Web: Send + Sync {
    fn open_browser(&self, address: &Url) -> Result<(), String>;

    /// `title` says what the window is for.
    fn open_window(&self, address: &Url, title: &str) -> Result<Opened, String>;
}

pub struct Opened {
    pub window: Box<dyn SignInWindow>,
    /// Brings the window to the front again.
    pub show: Box<dyn Fn() + Send>,
}

/// The gateway names the address, and it must not start anything else than a
/// web page.
pub fn web_address(address: &str) -> Result<Url, String> {
    let address = Url::parse(address)
        .ok()
        .filter(|address| is_web(address) && address.has_host());
    address.ok_or_else(|| "it has named no web page for the sign-in".into())
}

fn is_web(address: &Url) -> bool {
    matches!(address.scheme(), "http" | "https")
}

/// Where a sign-in page may go. The pages of the app itself have more rights,
/// and on Windows they look like a web page.
fn may_go_to(address: &Url) -> bool {
    let is_ours = |name: &str| name.trim_end_matches('.').ends_with(".localhost");
    match address.scheme() {
        "https" | "http" => address.domain().is_none_or(|name| !is_ours(name)),
        "about" | "blob" | "data" => true,
        _ => false,
    }
}

impl Web for AppHandle {
    fn open_browser(&self, address: &Url) -> Result<(), String> {
        let address = address.as_str();
        let is_open = if cfg!(target_os = "macos") {
            let result = Command::new("/usr/bin/open").arg(address).status();
            result.is_ok_and(|status| status.success())
        } else if cfg!(windows) {
            // It never says how it went.
            let mut command = Command::new("rundll32.exe");
            let command = command.args(["url.dll,FileProtocolHandler", address]);
            command.spawn().is_ok()
        } else {
            Command::new("xdg-open").arg(address).spawn().is_ok()
        };
        is_open
            .then_some(())
            .ok_or_else(|| "the browser of this computer does not open".into())
    }

    fn open_window(&self, address: &Url, title: &str) -> Result<Opened, String> {
        static NUMBER: AtomicU32 = AtomicU32::new(1);
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let (news, receiver) = channel();
        let (loaded, name) = (news.clone(), title.to_owned());
        let page = WebviewUrl::External(address.clone());
        let window = WebviewWindowBuilder::new(self, format!("sign-in-{number}"), page)
            .title(title)
            .inner_size(520.0, 720.0)
            // The browser of a company often remembers the person for weeks.
            // Here every sign-in starts empty, and nothing stays on the disk.
            .incognito(true)
            .on_navigation(may_go_to)
            .on_new_window(|_, _| NewWindowResponse::Deny)
            .on_download(|_, _| false)
            .on_page_load(move |window, page| {
                if page.event() == PageLoadEvent::Finished {
                    let _ = loaded.send(News::Loaded(page.url().clone()));
                } else if let Some(host) = page.url().host_str() {
                    // There is no address bar, so the title says who asks.
                    let _ = window.set_title(&format!("{host} - {name}"));
                }
            })
            .build()
            .map_err(|error| format!("the window for its sign-in does not open: {error}"))?;
        window.on_window_event(move |event| {
            if let WindowEvent::Destroyed = event {
                let _ = news.send(News::Closed);
            }
        });
        let shown = window.clone();
        Ok(Opened {
            window: Box::new(Window { window, receiver }),
            show: Box::new(move || {
                let _ = shown.unminimize().and_then(|()| shown.set_focus());
            }),
        })
    }
}

enum News {
    Loaded(Url),
    Closed,
}

struct Window {
    window: WebviewWindow,
    receiver: Receiver<News>,
}

impl SignInWindow for Window {
    fn next_page(&mut self, patience: Duration) -> Result<Option<WebPage>, WindowClosed> {
        let address = match self.receiver.recv_timeout(patience) {
            Ok(News::Loaded(address)) => address,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Ok(News::Closed) | Err(RecvTimeoutError::Disconnected) => return Err(WindowClosed),
        };
        // All of them belong to this sign-in, because the window started empty.
        let cookies = self.window.cookies().unwrap_or_default().into_iter();
        let cookies = cookies.map(|cookie| {
            let value = Secret::new(cookie.value().to_owned());
            (cookie.name().to_owned(), value)
        });
        Ok(Some(WebPage {
            address: address.into(),
            cookies: cookies.collect(),
            headers: Vec::new(),
        }))
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        let _ = self.window.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gateway_can_only_open_web_pages() {
        let good = web_address("https://login.example.com/saml?a=\"b c\"&d=e").unwrap();
        assert_eq!(
            good.as_str(),
            "https://login.example.com/saml?a=%22b%20c%22&d=e"
        );
        for bad in [
            "",
            "file:///etc/passwd",
            "ssh://host.example.com",
            "/usr/bin/true",
            "-a Calculator",
            "data:text/html,hello",
        ] {
            assert!(web_address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_sign_in_page_cannot_reach_the_pages_of_the_app() {
        let may = |address: &str| may_go_to(&Url::parse(address).unwrap());
        assert!(may("https://login.example.com/"));
        assert!(may("http://127.0.0.1:8080/login"));
        assert!(may("about:blank"));
        for ours in [
            "tauri://localhost/",
            "http://tauri.localhost/",
            "https://TAURI.localhost./",
            "ipc://localhost/list_hosts",
            "file:///etc/passwd",
        ] {
            assert!(!may(ours), "{ours}");
        }
    }
}
