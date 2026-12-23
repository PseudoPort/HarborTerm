//! The C side of libopenconnect. Every call into the library is in this file.
//!
//! The layouts and names come from `openconnect.h` of version 9.21, API 5.9.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::fs::File;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use harborterm_core::route::parse_network;
use tokio::sync::{oneshot, watch};
use zeroize::Zeroizing;

use crate::prompt::{
    Certificate, Choice, Field, FieldKind, Form, Level, Prompt, Secret, WebPage, WindowClosed,
};
use crate::system::{self, CommandPipe, Dll, RawCommandPipe, RawTunnel};
use crate::trail::Trail;
use crate::{EndReason, Error, Gateway, Line, Network};

/// The same name that OpenConnect's own tool sends.
const USER_AGENT: &CStr = c"AnyConnect-compatible OpenConnect VPN Agent";
/// Seconds between two tries to start the faster UDP channel.
const DTLS_RETRY: c_int = 60;
/// Seconds to keep trying after the network went away. The gateway forgets the
/// session long before that.
const RECONNECT_FOR: c_int = 24 * 60 * 60;
/// Seconds until the second try. Every further wait is this much longer.
const RECONNECT_INTERVAL: c_int = 3;
/// Seconds of silence before we ask the gateway for a sign of life. After twice
/// that time without an answer, the library connects again.
const SIGN_OF_LIFE: c_int = 20;

const FIELD_TEXT: c_int = 1;
const FIELD_PASSWORD: c_int = 2;
const FIELD_SELECT: c_int = 3;
const FIELD_HIDDEN: c_int = 4;
/// Some gateways want a code on a page that was made for browsers, and the
/// field for it only shows there.
const HIDDEN_CODE: &str = "challenge_code";
/// The library fills it in after a sign-in on a web page.
const FIELD_WEB_TOKEN: c_int = 6;
const FIELD_IGNORE: c_uint = 1;
/// How soon a sign-in on a web page hears that it has to stop.
const WINDOW_TURN: Duration = Duration::from_millis(200);

const FORM_ERROR: c_int = -1;
const FORM_OK: c_int = 0;
const FORM_CANCELLED: c_int = 1;
const FORM_NEW_GROUP: c_int = 2;

const COMMAND_CANCEL: &[u8] = b"x";
/// Hangs up, and returns from the main loop with the session still valid.
const COMMAND_PAUSE: &[u8] = b"p";

// The C library's error numbers, which the main loop returns as negatives.
const EPERM: c_int = 1;
const EINTR: c_int = 4;
const EPIPE: c_int = 32;
const EAGAIN: c_int = if cfg!(target_vendor = "apple") {
    35
} else {
    11
};

#[repr(C)]
struct Info {
    _private: [u8; 0],
}

#[repr(C)]
struct RawField {
    next: *mut RawField,
    kind: c_int,
    name: *mut c_char,
    label: *mut c_char,
    value: *mut c_char,
    flags: c_uint,
    reserved: *mut c_void,
}

#[repr(C)]
struct RawSelect {
    field: RawField,
    count: c_int,
    choices: *mut *mut RawChoice,
}

/// The library's own struct is longer. We only ever see pointers to it.
#[repr(C)]
struct RawChoice {
    name: *mut c_char,
    label: *mut c_char,
}

#[repr(C)]
struct RawForm {
    banner: *mut c_char,
    message: *mut c_char,
    error: *mut c_char,
    auth_id: *mut c_char,
    method: *mut c_char,
    action: *mut c_char,
    fields: *mut RawField,
    group: *mut RawSelect,
    group_selection: c_int,
}

#[repr(C)]
struct RawList {
    text: *const c_char,
    next: *mut RawList,
}

#[repr(C)]
struct RawNetwork {
    address: *const c_char,
    netmask: *const c_char,
    address6: *const c_char,
    netmask6: *const c_char,
    dns: [*const c_char; 3],
    nbns: [*const c_char; 3],
    domain: *const c_char,
    proxy_pac: *const c_char,
    mtu: c_int,
    split_dns: *const RawList,
    split_includes: *const RawList,
    split_excludes: *const RawList,
    gateway: *mut c_char,
}

/// Names and values take turns, and a null comes last.
#[repr(C)]
struct RawWebPage {
    address: *const c_char,
    cookies: *const *const c_char,
    headers: *const *const c_char,
}

type OnCertificate = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type OnNewConfig = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int;
type OnForm = unsafe extern "C" fn(*mut c_void, *mut RawForm) -> c_int;
type OnLog = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, ...);
type OnTunnel = unsafe extern "C" fn(*mut c_void);
type OnSocket = unsafe extern "C" fn(*mut c_void, c_int);
type OnWebPage = unsafe extern "C" fn(*mut Info, *const c_char, *mut c_void) -> c_int;

macro_rules! functions {
    ($($(#[$only:meta])* $name:ident: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        struct Functions {
            $($(#[$only])* $name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl Functions {
            /// # Safety
            /// The DLL must be libopenconnect with API 5.
            unsafe fn find(dll: &Dll) -> Result<Self, libloading::Error> {
                Ok(Self {
                    $($(#[$only])* $name: *unsafe {
                        dll.get(concat!("openconnect_", stringify!($name), "\0").as_bytes())
                    }?,)*
                })
            }
        }
    };
}

functions! {
    init_ssl: fn() -> c_int;
    get_version: fn() -> *const c_char;
    vpninfo_new: fn(*const c_char, OnCertificate, OnNewConfig, OnForm, OnLog, *mut c_void) -> *mut Info;
    vpninfo_free: fn(*mut Info);
    set_loglevel: fn(*mut Info, c_int);
    set_setup_tun_handler: fn(*mut Info, OnTunnel);
    set_reconnected_handler: fn(*mut Info, OnTunnel);
    set_protect_socket_handler: fn(*mut Info, OnSocket);
    set_protocol: fn(*mut Info, *const c_char) -> c_int;
    set_external_browser_callback: fn(*mut Info, OnWebPage);
    set_webview_callback: fn(*mut Info, OnWebPage);
    webview_load_changed: fn(*mut Info, *const RawWebPage) -> c_int;
    set_dpd: fn(*mut Info, c_int);
    setup_cmd_pipe: fn(*mut Info) -> RawCommandPipe;
    #[cfg(target_vendor = "apple")]
    set_system_trust: fn(*mut Info, c_uint);
    #[cfg(target_vendor = "apple")]
    set_cafile: fn(*mut Info, *const c_char) -> c_int;
    parse_url: fn(*mut Info, *const c_char) -> c_int;
    reset_ssl: fn(*mut Info);
    obtain_cookie: fn(*mut Info) -> c_int;
    make_cstp_connection: fn(*mut Info) -> c_int;
    setup_dtls: fn(*mut Info, c_int) -> c_int;
    setup_tun_fd: fn(*mut Info, RawTunnel) -> c_int;
    mainloop: fn(*mut Info, c_int, c_int) -> c_int;
    get_ip_info: fn(*mut Info, *mut *const RawNetwork, *mut *const c_void, *mut *const c_void) -> c_int;
    get_auth_expiration: fn(*mut Info) -> i64;
    get_peer_cert_hash: fn(*mut Info) -> *const c_char;
    get_dnsname: fn(*mut Info) -> *const c_char;
    set_option_value: fn(*mut RawField, *const c_char) -> c_int;
}

/// The loaded OpenConnect library.
pub struct Library {
    functions: Functions,
    // Keeps the functions above valid.
    _dll: Dll,
}

impl std::fmt::Debug for Library {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Library").finish_non_exhaustive()
    }
}

impl Library {
    /// Where the library can be: next to the program, in the bundle of a Mac
    /// app, where our build script leaves it, or where Homebrew has it.
    pub fn find() -> Result<PathBuf, Error> {
        let mut folders = Vec::new();
        if let Ok(program) = std::env::current_exe()
            && let Some(folder) = program.parent()
        {
            folders.push(folder.to_owned());
            folders.push(folder.join("../Frameworks"));
        }
        if cfg!(debug_assertions) {
            let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            folders.push(repository.join("target/openconnect/bin"));
        }
        folders.extend(system::library_folders());
        folders
            .into_iter()
            .map(|folder| folder.join(system::LIBRARY))
            .find(|file| file.exists())
            .ok_or(Error::NoLibrary)
    }

    /// Loads the library with everything that it needs.
    pub fn load(path: &Path) -> Result<Arc<Self>, Error> {
        let failed = |error: &dyn std::fmt::Display| Error::Library(error.to_string());
        let path = std::path::absolute(path).map_err(|error| failed(&error))?;
        // SAFETY: this is OpenConnect. Loading it only runs the normal start
        // code of the C libraries.
        let dll = unsafe { system::load(&path) }.map_err(|error| failed(&error))?;
        // SAFETY: the types above match openconnect.h of the same version.
        let functions = unsafe { Functions::find(&dll) }.map_err(|error| failed(&error))?;
        // SAFETY: no arguments, and it may run more than once.
        if unsafe { (functions.init_ssl)() } != 0 {
            return Err(failed(&"its TLS library did not start"));
        }
        Ok(Arc::new(Self {
            functions,
            _dll: dll,
        }))
    }
}

/// Reaches a session from another thread, at any moment.
#[derive(Default)]
pub(crate) struct Remote(Mutex<RemoteState>);

#[derive(Default)]
enum RemoteState {
    #[default]
    NotStarted,
    SigningIn(ManuallyDrop<CommandPipe>),
    Working(ManuallyDrop<CommandPipe>),
    Stopped,
}

impl Remote {
    fn lock(&self) -> MutexGuard<'_, RemoteState> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn stop(&self) {
        let mut state = self.lock();
        if let RemoteState::SigningIn(pipe) | RemoteState::Working(pipe) = &*state {
            // The library may be gone already, and then there is nothing to stop.
            let _ = (&**pipe).write_all(COMMAND_CANCEL);
        }
        *state = RemoteState::Stopped;
    }

    /// Makes the library give up what it waits for now.
    fn interrupt(&self) {
        if let RemoteState::SigningIn(pipe) = &*self.lock() {
            let _ = (&**pipe).write_all(COMMAND_CANCEL);
        }
    }

    /// Connects again at once, with the same session. Only useful when the old
    /// connection is lost, or when that is likely.
    pub(crate) fn reconnect(&self) {
        if let RemoteState::Working(pipe) = &*self.lock() {
            let _ = (&**pipe).write_all(COMMAND_PAUSE);
        }
    }

    /// False when somebody asked to stop before the session began.
    fn attach(&self, pipe: CommandPipe) -> bool {
        // The library closes the pipe itself.
        let pipe = ManuallyDrop::new(pipe);
        let mut state = self.lock();
        if matches!(*state, RemoteState::Stopped) {
            return false;
        }
        *state = RemoteState::SigningIn(pipe);
        true
    }

    fn works(&self) {
        let mut state = self.lock();
        *state = match std::mem::replace(&mut *state, RemoteState::Stopped) {
            RemoteState::SigningIn(pipe) => RemoteState::Working(pipe),
            other => other,
        };
    }

    fn detach(&self) {
        *self.lock() = RemoteState::Stopped;
    }

    fn was_stopped(&self) -> bool {
        matches!(*self.lock(), RemoteState::Stopped)
    }
}

/// Who hears about the session.
pub(crate) struct Listeners {
    /// Told once, when the tunnel is up.
    pub(crate) ready: oneshot::Sender<Ready>,
    pub(crate) line: watch::Sender<Line>,
}

pub(crate) struct Ready {
    pub(crate) network: Network,
    /// The gateway ends the session at this time.
    pub(crate) until: Option<SystemTime>,
}

/// What the callbacks need. The library gives them a pointer to it.
struct Context {
    library: Arc<Library>,
    info: *mut Info,
    prompt: Box<dyn Prompt>,
    /// OpenConnect's end of the pipe, until the tunnel is up.
    pipe: Option<File>,
    /// The same end, when the library leaves it to us to close it.
    in_use: Option<File>,
    ready: Option<oneshot::Sender<Ready>>,
    line: watch::Sender<Line>,
    remote: Arc<Remote>,
    group: Option<CString>,
    /// What the last form came to.
    form: c_int,
    /// The library now knows the group, but could not go on with it.
    start_over: bool,
    /// A web page has been part of this sign-in.
    had_web_page: bool,
    /// Why the sign-in had to end, when we know it better than the library.
    failure: Option<String>,
    /// The newest error messages, because the library's results are only numbers.
    errors: Vec<String>,
    trail: Trail,
    /// The most detail that the prompt wants to have in its log.
    level: Level,
}

/// One sign-in and the connection after it. It belongs to one thread.
pub(crate) struct Session {
    library: Arc<Library>,
    info: *mut Info,
    context: *mut Context,
    remote: Arc<Remote>,
    // The library reads it when it connects.
    #[cfg(target_vendor = "apple")]
    trusted: Option<tempfile::NamedTempFile>,
}

impl Session {
    pub(crate) fn new(
        library: Arc<Library>,
        prompt: Box<dyn Prompt>,
        pipe: File,
        listeners: Listeners,
        remote: Arc<Remote>,
    ) -> Result<Self, Error> {
        let level = prompt.log_level();
        let context = Box::into_raw(Box::new(Context {
            library: library.clone(),
            info: ptr::null_mut(),
            prompt,
            pipe: Some(pipe),
            in_use: None,
            ready: Some(listeners.ready),
            line: listeners.line,
            remote: remote.clone(),
            group: None,
            form: FORM_OK,
            start_over: false,
            had_web_page: false,
            failure: None,
            errors: Vec::new(),
            trail: Trail::default(),
            level,
        }));
        let functions = &library.functions;
        // SAFETY: the callbacks have the types from openconnect.h. `context`
        // lives until `drop`, after the library's last call.
        let info = unsafe {
            (functions.vpninfo_new)(
                USER_AGENT.as_ptr(),
                on_certificate,
                on_new_config,
                on_form,
                on_log,
                context.cast(),
            )
        };
        if info.is_null() {
            // SAFETY: it came from Box::into_raw and nobody else has it.
            drop(unsafe { Box::from_raw(context) });
            return Err(Error::Library("it could not start a session".into()));
        }
        let session = Self {
            info,
            context,
            remote,
            library: library.clone(),
            #[cfg(target_vendor = "apple")]
            trusted: system::trusted_certificates(),
        };
        // SAFETY: `info` is valid, and no callback runs before `sign_in`. The
        // pipe stays open until `vpninfo_free`. `Remote` never closes it, and
        // forgets it before that.
        let pipe = unsafe {
            (*context).info = info;
            (functions.set_setup_tun_handler)(info, on_tunnel);
            (functions.set_reconnected_handler)(info, on_reconnected);
            (functions.set_protect_socket_handler)(info, on_socket);
            (functions.set_external_browser_callback)(info, on_browser);
            (functions.set_webview_callback)(info, on_window);
            (functions.set_dpd)(info, SIGN_OF_LIFE);
            system::command_pipe((functions.setup_cmd_pipe)(info))
        };
        let pipe = pipe.ok_or(Error::Library("it could not make its command pipe".into()))?;
        if !session.remote.attach(pipe) {
            return Err(Error::Cancelled);
        }
        #[cfg(target_vendor = "apple")]
        session.trust_like_this_mac();
        Ok(session)
    }

    /// Without the list, the library keeps to its own one. The person then has
    /// to look at more certificates, but nothing gets trusted by mistake.
    #[cfg(target_vendor = "apple")]
    fn trust_like_this_mac(&self) {
        use std::os::unix::ffi::OsStrExt;

        let file = self.trusted.as_ref();
        let Some(path) =
            file.and_then(|file| CString::new(file.path().as_os_str().as_bytes()).ok())
        else {
            return;
        };
        let functions = &self.library.functions;
        // SAFETY: `info` is valid and the library copies the text.
        unsafe {
            if (functions.set_cafile)(self.info, path.as_ptr()) == 0 {
                (functions.set_system_trust)(self.info, 0);
            }
        }
    }

    pub(crate) fn sign_in(&self, gateway: &Gateway) -> Result<(), Error> {
        let functions = &self.library.functions;
        let protocol = crate::protocol_name(gateway.protocol);
        // SAFETY: `info` is valid and the library copies the text.
        if unsafe { (functions.set_protocol)(self.info, protocol.as_ptr()) } != 0 {
            return Err(Error::Library(self.reason()));
        }
        let url = CString::new(gateway.address.as_str())
            .map_err(|error| Error::Gateway(error.to_string()))?;
        // SAFETY: `info` is valid and the library copies the text.
        if unsafe { (functions.parse_url)(self.info, url.as_ptr()) } != 0 {
            return Err(Error::Gateway(self.reason()));
        }
        // SAFETY: the library's own text, which never changes.
        let version = unsafe { text((functions.get_version)()) };
        let trail = Trail::new(&version.unwrap_or_default(), gateway.protocol);
        // The trail needs more detail than most logs.
        // SAFETY: `context` is ours, and no callback runs now.
        let level = unsafe {
            (*self.context).trail = trail;
            (*self.context).level
        };
        let set_level = |level: Level| {
            // SAFETY: as above.
            unsafe { (functions.set_loglevel)(self.info, level as c_int) };
        };
        set_level(level.max(Level::Debug));
        // SAFETY: `info` is valid. Callbacks run on this thread.
        let mut result = unsafe { (functions.obtain_cookie)(self.info) };
        // SAFETY: no callback runs now.
        if result != 0 && unsafe { std::mem::take(&mut (*self.context).start_over) } {
            // SAFETY: as above.
            unsafe { (functions.reset_ssl)(self.info) };
            if !self.remote.was_stopped() {
                // SAFETY: as above.
                result = unsafe { (functions.obtain_cookie)(self.info) };
            }
        }
        set_level(level);
        match result {
            0 => Ok(()),
            result if result > 0 || self.remote.was_stopped() => Err(Error::Cancelled),
            _ => {
                // SAFETY: no callback runs now.
                let context = unsafe { &mut *self.context };
                let reason = match context.failure.take() {
                    Some(failure) => failure,
                    None if context.form == FORM_CANCELLED => return Err(Error::Cancelled),
                    None => {
                        let likely = context.trail.explain();
                        likely.unwrap_or_else(|| context.reason())
                    }
                };
                Err(Error::SignIn {
                    reason,
                    steps: context.trail.lines(),
                })
            }
        }
    }

    pub(crate) fn open_tunnel(&self) -> Result<(), Error> {
        let functions = &self.library.functions;
        // SAFETY: `info` is valid and signed in.
        if unsafe { (functions.make_cstp_connection)(self.info) } != 0 {
            return Err(if self.remote.was_stopped() {
                Error::Cancelled
            } else {
                Error::Tunnel(self.reason())
            });
        }
        // Without the UDP channel the VPN still works, only slower.
        // SAFETY: as above.
        unsafe { (functions.setup_dtls)(self.info, DTLS_RETRY) };
        Ok(())
    }

    /// Carries the traffic until the session ends.
    pub(crate) fn run(&self) -> EndReason {
        let mainloop = self.library.functions.mainloop;
        let result = loop {
            // SAFETY: `info` is valid and connected.
            match unsafe { mainloop(self.info, RECONNECT_FOR, RECONNECT_INTERVAL) } {
                // After a pause, the next round connects again.
                0 if !self.remote.was_stopped() => {}
                result => break -result,
            }
        };
        match result {
            // It was between two rounds.
            0 => EndReason::Disconnected,
            EINTR => EndReason::Disconnected,
            EPERM => EndReason::SessionExpired,
            EPIPE => EndReason::ClosedByGateway,
            _ => EndReason::Lost,
        }
    }

    fn reason(&self) -> String {
        // SAFETY: no callback runs now, so nobody else uses the context.
        unsafe { (*self.context).reason() }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.remote.detach();
        // SAFETY: nothing uses `info` after this, and the callbacks can not run
        // any more when the context goes.
        unsafe {
            (self.library.functions.vpninfo_free)(self.info);
            drop(Box::from_raw(self.context));
        }
    }
}

/// # Safety
/// `text` is null or a C string that lives long enough.
unsafe fn text(text: *const c_char) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: promised by the caller.
    let text = unsafe { CStr::from_ptr(text) }.to_string_lossy();
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_owned())
}

/// # Safety
/// `list` is null or a valid list.
unsafe fn list(mut list: *const RawList) -> Vec<String> {
    let mut found = Vec::new();
    // SAFETY: promised by the caller.
    while let Some(item) = unsafe { list.as_ref() } {
        // SAFETY: the same.
        found.extend(unsafe { text(item.text) });
        list = item.next;
    }
    found
}

unsafe extern "C" fn on_certificate(context: *mut c_void, problem: *const c_char) -> c_int {
    let context = context.cast::<Context>();
    // SAFETY: the library gives back our own pointer, and its texts are valid
    // during the callback. The borrow of the context starts after the calls,
    // because they may write to the log.
    let accepted = unsafe {
        let library = (*context).library.clone();
        let info = (*context).info;
        let certificate = Certificate {
            host: text((library.functions.get_dnsname)(info)).unwrap_or_default(),
            fingerprint: text((library.functions.get_peer_cert_hash)(info)).unwrap_or_default(),
            problem: text(problem).unwrap_or_default(),
        };
        let accepted = (*context).prompt.accept_certificate(&certificate);
        if !accepted {
            (*context).line.send_if_modified(|line| {
                let is_new = *line == Line::Down;
                if is_new {
                    *line = Line::Suspicious;
                }
                is_new
            });
        }
        accepted
    };
    if accepted { 0 } else { -1 }
}

/// The gateway's own profile file. The app does not use it.
unsafe extern "C" fn on_new_config(_: *mut c_void, _: *const c_char, _: c_int) -> c_int {
    0
}

unsafe extern "C" fn on_form(context: *mut c_void, form: *mut RawForm) -> c_int {
    // SAFETY: both pointers are valid during the callback, and the one call
    // below into the library does not call us back.
    let (context, form) = unsafe { (&mut *context.cast::<Context>(), &mut *form) };
    // SAFETY: as above.
    context.form = unsafe { context.fill_in(form) };
    context.form
}

/// The library now waits for the browser. It also does that when the form
/// before was not to be sent, and then only an interrupt gets it out of there.
unsafe extern "C" fn on_browser(
    _: *mut Info,
    address: *const c_char,
    context: *mut c_void,
) -> c_int {
    // SAFETY: our own pointer and a text that is valid during the callback.
    let (context, address) = unsafe { (&mut *context.cast::<Context>(), text(address)) };
    if context.form == FORM_OK {
        let address = address.unwrap_or_default();
        match context.prompt.open_browser(&address) {
            Ok(()) => return FORM_OK,
            Err(problem) => context.failure = Some(problem),
        }
    }
    context.start_over = context.form == FORM_NEW_GROUP;
    context.remote.interrupt();
    FORM_OK
}

unsafe extern "C" fn on_window(
    info: *mut Info,
    address: *const c_char,
    context: *mut c_void,
) -> c_int {
    // SAFETY: our own pointer and a text that is valid during the callback. The
    // library does not call us back from here.
    let (context, address) = unsafe { (&mut *context.cast::<Context>(), text(address)) };
    if context.form != FORM_OK {
        return context.form;
    }
    let mut window = match context.prompt.open_window(&address.unwrap_or_default()) {
        Ok(window) => window,
        Err(problem) => {
            context.failure = Some(problem);
            return FORM_ERROR;
        }
    };
    while !context.remote.was_stopped() {
        let page = match window.next_page(WINDOW_TURN) {
            Ok(Some(page)) => page,
            Ok(None) => continue,
            Err(WindowClosed) => return FORM_CANCELLED,
        };
        // SAFETY: `info` is valid during the callback.
        match unsafe { show(&context.library, info, &page) } {
            0 => return FORM_OK,
            result if result == -EAGAIN => {}
            _ => {
                context.failure = Some("the web page of the gateway reported an error".into());
                return FORM_ERROR;
            }
        }
    }
    FORM_CANCELLED
}

/// Lets the library look for the result of the sign-in on a page.
///
/// # Safety
/// `info` is valid.
unsafe fn show(library: &Library, info: *mut Info, page: &WebPage) -> c_int {
    let c_text = |text: &str| {
        let mut bytes = Zeroizing::new(text.as_bytes().to_vec());
        bytes.retain(|byte| *byte != 0);
        bytes.push(0);
        bytes
    };
    let texts = |pairs: &[(String, Secret)]| -> Vec<Zeroizing<Vec<u8>>> {
        let pairs = pairs.iter();
        pairs
            .flat_map(|(name, value)| [c_text(name), c_text(value)])
            .collect()
    };
    let pointers = |texts: &[Zeroizing<Vec<u8>>]| -> Vec<*const c_char> {
        let texts = texts.iter().map(|text| text.as_ptr().cast());
        texts.chain([ptr::null()]).collect()
    };
    let address = c_text(&page.address);
    let (cookies, headers) = (texts(&page.cookies), texts(&page.headers));
    let (cookies, headers) = (pointers(&cookies), pointers(&headers));
    let raw = RawWebPage {
        address: address.as_ptr().cast(),
        cookies: cookies.as_ptr(),
        headers: headers.as_ptr(),
    };
    // SAFETY: all texts end with a zero, both lists with a null, and all of
    // them live until the call is over. The library makes its own copies.
    unsafe { (library.functions.webview_load_changed)(info, &raw) }
}

impl Context {
    fn reason(&self) -> String {
        if self.errors.is_empty() {
            "it gave no reason".into()
        } else {
            self.errors.join("; ")
        }
    }

    /// # Safety
    /// `raw` comes from the library, during its form callback.
    unsafe fn fill_in(&mut self, raw: &mut RawForm) -> c_int {
        // SAFETY: the texts belong to the form.
        let mut form = unsafe {
            Form {
                banner: text(raw.banner),
                message: text(raw.message),
                error: text(raw.error),
                fields: Vec::new(),
                steps: Vec::new(),
            }
        };

        // Another group can mean other fields, so the group goes first and the
        // gateway then sends the form again.
        if !raw.group.is_null() {
            let field = raw.group.cast::<RawField>();
            let mut is_new = false;
            if self.group.is_none() {
                // SAFETY: a select field from the library.
                let mut choices = unsafe { choices(raw.group) };
                let usual = usize::try_from(raw.group_selection).unwrap_or_default();
                if let Some(usual) = choices.get_mut(usual) {
                    usual.is_usual = true;
                }
                // SAFETY: as above.
                let group = unsafe { self.ask_group(&form, field, choices.clone()) };
                let Some(group) = group else {
                    return FORM_CANCELLED;
                };
                let mut usual = choices.iter().filter(|choice| choice.is_usual);
                is_new = !usual.any(|usual| usual.name.as_bytes() == group.as_bytes());
                if choices.len() > 1 {
                    self.trail.group(!is_new);
                }
                self.group = Some(group);
            }
            if let Some(group) = &self.group {
                // SAFETY: a valid field, and the library looks the text up in its own list.
                if unsafe { (self.library.functions.set_option_value)(field, group.as_ptr()) } != 0
                {
                    // The gateway does not have this group any more.
                    self.group = None;
                    return FORM_ERROR;
                }
            }
            if is_new {
                return FORM_NEW_GROUP;
            }
        }

        let mut fields = Vec::new();
        let mut has_web_page = false;
        let mut next = raw.fields;
        // SAFETY: the library's own list.
        while let Some(field) = unsafe { next.as_ref() } {
            let pointer = next;
            next = field.next;
            if field.flags & FIELD_IGNORE != 0 || pointer == raw.group.cast() {
                continue;
            }
            has_web_page |= field.kind == FIELD_WEB_TOKEN;
            // SAFETY: the texts belong to the form.
            let (name, label) = unsafe { (text(field.name), text(field.label)) };
            let name = name.unwrap_or_default();
            if field.kind == FIELD_HIDDEN && name == HIDDEN_CODE {
                form.fields.push(Field {
                    name,
                    label: "Code".into(),
                    kind: FieldKind::Password,
                });
                fields.push(pointer);
                continue;
            }
            // SAFETY: the kind says which struct it is.
            let Some(kind) = (unsafe { field_kind(pointer) }) else {
                continue;
            };
            form.fields.push(Field {
                label: label.unwrap_or_else(|| name.clone()),
                name,
                kind,
            });
            fields.push(pointer);
        }

        if has_web_page {
            // The browser remembers who the person is. The same page again would
            // only end in the same error, over and over.
            if std::mem::replace(&mut self.had_web_page, true) {
                self.failure = Some(form.error.unwrap_or_else(|| self.reason()));
                return FORM_ERROR;
            }
            self.trail.web_page();
            if form.fields.is_empty() {
                return FORM_OK;
            }
        }
        self.trail.form(&form);
        if form.error.is_some() {
            form.steps = self.trail.lines();
        }
        let Some(answers) = self.prompt.fill_in(&form) else {
            return FORM_CANCELLED;
        };
        if answers.len() != fields.len() {
            return FORM_ERROR;
        }
        for (field, answer) in fields.into_iter().zip(answers) {
            let mut answer = Zeroizing::new(answer.as_bytes().to_vec());
            answer.push(0);
            // SAFETY: a valid field and a text that ends with a zero. The
            // library makes its own copy.
            let result =
                unsafe { (self.library.functions.set_option_value)(field, answer.as_ptr().cast()) };
            if result != 0 {
                return FORM_ERROR;
            }
        }
        FORM_OK
    }

    /// # Safety
    /// `group` is a valid field.
    unsafe fn ask_group(
        &mut self,
        form: &Form,
        group: *mut RawField,
        choices: Vec<Choice>,
    ) -> Option<CString> {
        // SAFETY: promised by the caller.
        let (name, label) = unsafe { (text((*group).name), text((*group).label)) };
        let answer = match choices.as_slice() {
            [only] => Zeroizing::new(only.name.clone()),
            _ => {
                let form = Form {
                    fields: vec![Field {
                        name: name.unwrap_or_default(),
                        label: label.unwrap_or_else(|| "Group".into()),
                        kind: FieldKind::Choice(choices),
                    }],
                    ..form.clone()
                };
                self.trail.form(&form);
                self.prompt.fill_in(&form)?.into_iter().next()?
            }
        };
        CString::new(answer.as_str()).ok()
    }
}

/// `None` for a field that the library fills in by itself.
///
/// # Safety
/// `field` is valid, and a select field really is a `RawSelect`.
unsafe fn field_kind(field: *mut RawField) -> Option<FieldKind> {
    // SAFETY: promised by the caller.
    match unsafe { (*field).kind } {
        FIELD_TEXT => Some(FieldKind::Text),
        FIELD_PASSWORD => Some(FieldKind::Password),
        // SAFETY: promised by the caller.
        FIELD_SELECT => Some(FieldKind::Choice(unsafe { choices(field.cast()) })),
        _ => None,
    }
}

/// # Safety
/// `select` is a valid select field.
unsafe fn choices(select: *mut RawSelect) -> Vec<Choice> {
    // SAFETY: promised by the caller.
    unsafe {
        let count = usize::try_from((*select).count).unwrap_or(0);
        (0..count)
            .filter_map(|index| {
                let choice = *(*select).choices.add(index);
                let name = text((*choice).name)?;
                Some(Choice {
                    label: text((*choice).label).unwrap_or_else(|| name.clone()),
                    name,
                    is_usual: false,
                })
            })
            .collect()
    }
}

unsafe extern "C" fn on_log(context: *mut c_void, level: c_int, format: *const c_char, args: ...) {
    let mut buffer = [0u8; 2048];
    // SAFETY: the library gives us a format and the arguments for it.
    if unsafe { system::print(&mut buffer, format, args) } < 0 {
        return;
    }
    let message = CStr::from_bytes_until_nul(&buffer).unwrap_or_default();
    let message = message.to_string_lossy();
    let message = message.trim_end();
    let level = match level {
        ..=0 => Level::Error,
        1 => Level::Info,
        2 => Level::Debug,
        _ => Level::Trace,
    };
    // SAFETY: our own pointer, and no other borrow of the context is alive
    // while the library writes to the log.
    let context = unsafe { &mut *context.cast::<Context>() };
    if level == Level::Error {
        context.trail.read_error(message);
        if context.errors.len() == 3 {
            context.errors.remove(0);
        }
        context.errors.push(message.to_owned());
    } else {
        context.trail.read(message);
    }
    if level <= context.level {
        context.prompt.log(level, message);
    }
}

/// The gateway has given us an address, so the packets can start.
unsafe extern "C" fn on_tunnel(context: *mut c_void) {
    let context = context.cast::<Context>();
    // SAFETY: our own pointer. Each borrow ends before the next call into the
    // library, because that may write to the log.
    unsafe {
        let library = (*context).library.clone();
        let info = (*context).info;
        let Some(pipe) = (*context).pipe.take() else {
            return;
        };
        let network = read_network(&library, info);
        let until = (library.functions.get_auth_expiration)(info);
        let set = |tunnel| (library.functions.setup_tun_fd)(info, tunnel);
        let Some(in_use) = system::hand_over(pipe, set) else {
            return;
        };
        (*context).in_use = in_use;
        (*context).remote.works();
        (*context).line.send_replace(Line::Up);
        if let (Some(ready), Some(network)) = ((*context).ready.take(), network) {
            let until = u64::try_from(until).ok().filter(|until| *until > 0);
            // Nobody waits any more when the person gave up. `Remote` ends the
            // session then.
            let _ = ready.send(Ready {
                network,
                until: until.map(|until| SystemTime::UNIX_EPOCH + Duration::from_secs(until)),
            });
        }
    }
}

/// The library makes a new connection. Once the tunnel is up, that means that
/// the old one is lost. The faster channel over UDP comes and goes all the time.
unsafe extern "C" fn on_socket(context: *mut c_void, socket: c_int) {
    // SAFETY: our own pointer and an open socket, during the callback.
    unsafe {
        if system::is_tcp(socket) {
            let context = context.cast::<Context>();
            (*context).line.send_if_modified(|line| {
                let was_up = *line == Line::Up;
                if was_up {
                    *line = Line::Down;
                }
                was_up
            });
        }
    }
}

unsafe extern "C" fn on_reconnected(context: *mut c_void) {
    // SAFETY: our own pointer, during the callback.
    unsafe { (*context.cast::<Context>()).line.send_replace(Line::Up) };
}

/// # Safety
/// `info` is connected, and this is its own thread.
unsafe fn read_network(library: &Library, info: *mut Info) -> Option<Network> {
    let mut raw = ptr::null();
    // SAFETY: promised by the caller. The library allows null for the options,
    // and the texts stay valid until its main loop goes on.
    unsafe {
        let result =
            (library.functions.get_ip_info)(info, &mut raw, ptr::null_mut(), ptr::null_mut());
        if result != 0 || raw.is_null() {
            return None;
        }
        let raw = &*raw;
        // An IPv6 address may come alone or only with its prefix.
        let address6 = text(raw.address6).or_else(|| {
            let network = text(raw.netmask6)?;
            Some(network.split('/').next()?.to_owned())
        });
        let addresses = [text(raw.address), address6];
        let networks = |list: *const RawList| {
            self::list(list)
                .iter()
                .filter_map(|network| parse_network(network))
                .collect()
        };
        let mut network = Network {
            addresses: addresses
                .iter()
                .flatten()
                .filter_map(|address| address.parse().ok())
                .collect(),
            mtu: usize::try_from(raw.mtu).unwrap_or(0),
            dns_servers: raw
                .dns
                .iter()
                .filter_map(|server| text(*server)?.parse().ok())
                .collect(),
            domain: text(raw.domain),
            networks: networks(raw.split_includes),
            excluded: networks(raw.split_excludes),
            names: list(raw.split_dns),
        };
        network.fill_in_defaults();
        Some(network)
    }
}
