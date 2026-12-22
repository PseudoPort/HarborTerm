//! The C side of libopenconnect. Every call into the library is in this file.
//!
//! The layouts and names come from `openconnect.h` of version 9.21, API 5.9.
#![allow(unsafe_code)]

use std::ffi::{CStr, CString, VaList, c_char, c_int, c_uint, c_void};
use std::fs::File;
use std::io::Write;
use std::mem::ManuallyDrop;
use std::net::TcpStream;
use std::os::windows::io::{FromRawHandle, FromRawSocket, IntoRawHandle, RawHandle, RawSocket};
use std::path::Path;
use std::ptr;
use std::sync::{Arc, Mutex, PoisonError};

use libloading::os::windows::{
    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as Dll,
};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::network::parse_network;
use crate::prompt::{Certificate, Choice, Field, FieldKind, Form, Level, Prompt};
use crate::{EndReason, Error, Network};

/// The same name that OpenConnect's own tool sends.
const USER_AGENT: &CStr = c"AnyConnect-compatible OpenConnect VPN Agent";
/// Seconds between two tries to start the faster UDP channel.
const DTLS_RETRY: c_int = 60;
/// Seconds to keep trying after the network went away.
const RECONNECT_FOR: c_int = 300;
const RECONNECT_INTERVAL: c_int = 10;

const FIELD_TEXT: c_int = 1;
const FIELD_PASSWORD: c_int = 2;
const FIELD_SELECT: c_int = 3;
const FIELD_IGNORE: c_uint = 1;

const FORM_ERROR: c_int = -1;
const FORM_OK: c_int = 0;
const FORM_CANCELLED: c_int = 1;
const FORM_NEW_GROUP: c_int = 2;

const COMMAND_CANCEL: &[u8] = b"x";

// The C library's error numbers, which the main loop returns as negatives.
const EPERM: c_int = 1;
const EINTR: c_int = 4;
const EPIPE: c_int = 32;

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

type OnCertificate = unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int;
type OnNewConfig = unsafe extern "C" fn(*mut c_void, *const c_char, c_int) -> c_int;
type OnForm = unsafe extern "C" fn(*mut c_void, *mut RawForm) -> c_int;
type OnLog = unsafe extern "C" fn(*mut c_void, c_int, *const c_char, ...);
type OnTunnel = unsafe extern "C" fn(*mut c_void);

unsafe extern "C" {
    /// What `vsnprintf` really calls. Microsoft's C library has `vsnprintf` only
    /// in its headers, so Rust can not link to that name there.
    fn __stdio_common_vsprintf(
        options: u64,
        out: *mut c_char,
        size: usize,
        format: *const c_char,
        locale: *const c_void,
        args: VaList<'_>,
    ) -> c_int;
}

/// Cuts long texts off and still ends them with a zero.
const PRINTF_AS_IN_C99: u64 = 2;

macro_rules! functions {
    ($($name:ident: fn($($argument:ty),*) $(-> $result:ty)?;)*) => {
        struct Functions {
            $($name: unsafe extern "C" fn($($argument),*) $(-> $result)?,)*
        }

        impl Functions {
            /// # Safety
            /// The DLL must be libopenconnect with API 5.
            unsafe fn find(dll: &Dll) -> Result<Self, libloading::Error> {
                Ok(Self {
                    $($name: *unsafe {
                        dll.get(concat!("openconnect_", stringify!($name), "\0").as_bytes())
                    }?,)*
                })
            }
        }
    };
}

functions! {
    init_ssl: fn() -> c_int;
    vpninfo_new: fn(*const c_char, OnCertificate, OnNewConfig, OnForm, OnLog, *mut c_void) -> *mut Info;
    vpninfo_free: fn(*mut Info);
    set_loglevel: fn(*mut Info, c_int);
    set_setup_tun_handler: fn(*mut Info, OnTunnel);
    setup_cmd_pipe: fn(*mut Info) -> RawSocket;
    parse_url: fn(*mut Info, *const c_char) -> c_int;
    obtain_cookie: fn(*mut Info) -> c_int;
    make_cstp_connection: fn(*mut Info) -> c_int;
    setup_dtls: fn(*mut Info, c_int) -> c_int;
    setup_tun_fd: fn(*mut Info, isize) -> c_int;
    mainloop: fn(*mut Info, c_int, c_int) -> c_int;
    get_ip_info: fn(*mut Info, *mut *const RawNetwork, *mut *const c_void, *mut *const c_void) -> c_int;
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
    /// Loads the DLL. Its own libraries must be in the same folder. Windows
    /// looks there and in its system folder, and nowhere else.
    pub fn load(path: &Path) -> Result<Arc<Self>, Error> {
        let failed = |error: &dyn std::fmt::Display| Error::Library(error.to_string());
        let path = std::path::absolute(path).map_err(|error| failed(&error))?;
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        // SAFETY: this is our own build of OpenConnect. Loading it only runs
        // the normal start code of the C libraries.
        let dll = unsafe { Dll::load_with_flags(&path, flags) }.map_err(|error| failed(&error))?;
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

/// Ends a session from another thread, at any moment.
#[derive(Default)]
pub(crate) struct Stopper(Mutex<StopState>);

#[derive(Default)]
enum StopState {
    #[default]
    NotStarted,
    Running(ManuallyDrop<TcpStream>),
    Stopped,
}

impl Stopper {
    pub(crate) fn stop(&self) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let StopState::Running(socket) = &*state {
            // The library may be gone already, and then there is nothing to stop.
            let _ = (&**socket).write_all(COMMAND_CANCEL);
        }
        *state = StopState::Stopped;
    }

    /// False when somebody asked to stop before the session began.
    fn attach(&self, socket: TcpStream) -> bool {
        // The library closes the socket itself.
        let socket = ManuallyDrop::new(socket);
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*state, StopState::Stopped) {
            return false;
        }
        *state = StopState::Running(socket);
        true
    }

    fn detach(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = StopState::Stopped;
    }
}

/// What the callbacks need. The library gives them a pointer to it.
struct Context {
    library: Arc<Library>,
    info: *mut Info,
    prompt: Box<dyn Prompt>,
    /// OpenConnect's end of the pipe, until the tunnel is up.
    pipe: Option<File>,
    ready: Option<oneshot::Sender<Network>>,
    group: Option<CString>,
    /// The newest error messages, because the library's results are only numbers.
    errors: Vec<String>,
}

/// One sign-in and the connection after it. It belongs to one thread.
pub(crate) struct Session {
    library: Arc<Library>,
    info: *mut Info,
    context: *mut Context,
    stopper: Arc<Stopper>,
}

impl Session {
    pub(crate) fn new(
        library: Arc<Library>,
        prompt: Box<dyn Prompt>,
        pipe: File,
        ready: oneshot::Sender<Network>,
        stopper: Arc<Stopper>,
    ) -> Result<Self, Error> {
        let level = prompt.log_level() as c_int;
        let context = Box::into_raw(Box::new(Context {
            library: library.clone(),
            info: ptr::null_mut(),
            prompt,
            pipe: Some(pipe),
            ready: Some(ready),
            group: None,
            errors: Vec::new(),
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
            stopper,
            library: library.clone(),
        };
        // SAFETY: `info` is valid, and no callback runs before `sign_in`.
        let socket = unsafe {
            (*context).info = info;
            (functions.set_loglevel)(info, level);
            (functions.set_setup_tun_handler)(info, on_tunnel);
            (functions.setup_cmd_pipe)(info)
        };
        if socket == RawSocket::MAX {
            return Err(Error::Library("it could not make its command pipe".into()));
        }
        // SAFETY: a connected socket that stays open until `vpninfo_free`.
        // `Stopper` never closes it, and forgets it before that.
        if !session
            .stopper
            .attach(unsafe { TcpStream::from_raw_socket(socket) })
        {
            return Err(Error::Cancelled);
        }
        Ok(session)
    }

    pub(crate) fn sign_in(&self, gateway: &str) -> Result<(), Error> {
        let functions = &self.library.functions;
        let url = CString::new(gateway).map_err(|error| Error::Gateway(error.to_string()))?;
        // SAFETY: `info` is valid and the library copies the text.
        if unsafe { (functions.parse_url)(self.info, url.as_ptr()) } != 0 {
            return Err(Error::Gateway(self.reason()));
        }
        // SAFETY: `info` is valid. Callbacks run on this thread.
        match unsafe { (functions.obtain_cookie)(self.info) } {
            0 => Ok(()),
            result if result > 0 || self.was_stopped() => Err(Error::Cancelled),
            _ => Err(Error::SignIn(self.reason())),
        }
    }

    pub(crate) fn open_tunnel(&self) -> Result<(), Error> {
        let functions = &self.library.functions;
        // SAFETY: `info` is valid and signed in.
        if unsafe { (functions.make_cstp_connection)(self.info) } != 0 {
            return Err(if self.was_stopped() {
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
        // SAFETY: `info` is valid and connected.
        match -unsafe { mainloop(self.info, RECONNECT_FOR, RECONNECT_INTERVAL) } {
            EINTR => EndReason::Disconnected,
            EPERM => EndReason::SessionExpired,
            EPIPE => EndReason::ClosedByGateway,
            _ => EndReason::Lost,
        }
    }

    fn was_stopped(&self) -> bool {
        let state = self.stopper.0.lock();
        matches!(
            *state.unwrap_or_else(PoisonError::into_inner),
            StopState::Stopped
        )
    }

    fn reason(&self) -> String {
        // SAFETY: no callback runs now, so nobody else uses the context.
        let errors = unsafe { &(*self.context).errors };
        if errors.is_empty() {
            "it gave no reason".into()
        } else {
            errors.join("; ")
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stopper.detach();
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
        (*context).prompt.accept_certificate(&certificate)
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
    unsafe { context.fill_in(form) }
}

impl Context {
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
            }
        };

        // Another group can mean other fields, so the group goes first and the
        // gateway then sends the form again.
        if !raw.group.is_null() {
            let field = raw.group.cast::<RawField>();
            let is_new = self.group.is_none();
            if is_new {
                // SAFETY: a select field from the library.
                let Some(group) = (unsafe { self.ask_group(&form, raw.group) }) else {
                    return FORM_CANCELLED;
                };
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
        let mut next = raw.fields;
        // SAFETY: the library's own list.
        while let Some(field) = unsafe { next.as_ref() } {
            let pointer = next;
            next = field.next;
            if field.flags & FIELD_IGNORE != 0 || pointer == raw.group.cast() {
                continue;
            }
            // SAFETY: the kind says which struct it is.
            let Some(kind) = (unsafe { field_kind(pointer) }) else {
                continue;
            };
            // SAFETY: the texts belong to the form.
            let (name, label) = unsafe { (text(field.name), text(field.label)) };
            let name = name.unwrap_or_default();
            form.fields.push(Field {
                label: label.unwrap_or_else(|| name.clone()),
                name,
                kind,
            });
            fields.push(pointer);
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
    /// `group` is a valid select field.
    unsafe fn ask_group(&mut self, form: &Form, group: *mut RawSelect) -> Option<CString> {
        // SAFETY: promised by the caller.
        let (name, label, choices) = unsafe {
            let field = &(*group).field;
            (text(field.name), text(field.label), choices(group))
        };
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
                })
            })
            .collect()
    }
}

unsafe extern "C" fn on_log(context: *mut c_void, level: c_int, format: *const c_char, args: ...) {
    let mut buffer = [0u8; 2048];
    // SAFETY: C's own function gets the format and arguments that belong
    // together, and the real size of the buffer. It always ends with a zero.
    let written = unsafe {
        __stdio_common_vsprintf(
            PRINTF_AS_IN_C99,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            format,
            ptr::null(),
            args,
        )
    };
    if written < 0 {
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
        if context.errors.len() == 3 {
            context.errors.remove(0);
        }
        context.errors.push(message.to_owned());
    }
    context.prompt.log(level, message);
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
        let handle: RawHandle = pipe.into_raw_handle();
        if (library.functions.setup_tun_fd)(info, handle as isize) != 0 {
            // The library did not take it, so it is still ours to close.
            drop(File::from_raw_handle(handle));
            return;
        }
        if let (Some(ready), Some(network)) = ((*context).ready.take(), network) {
            // Nobody waits any more when the person gave up. `Stopper` ends the
            // session then.
            let _ = ready.send(network);
        }
    }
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
