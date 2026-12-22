//! What the library needs from macOS and other Unix systems.
#![allow(unsafe_code)]

use std::ffi::{VaList, c_char, c_int};
use std::fs::File;
use std::io;
#[cfg(target_vendor = "apple")]
use std::io::Write;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixDatagram as StdDatagram;
use std::path::{Path, PathBuf};
use std::sync::Once;

pub(crate) use libloading::os::unix::Library as Dll;
use socket2::{SockRef, Type};
#[cfg(target_vendor = "apple")]
use tempfile::NamedTempFile;
use tokio::net::UnixDatagram;

use super::PacketPipe;

/// The end of the library's command pipe that we write to.
pub(crate) type CommandPipe = File;
/// How the library takes our end of the tunnel.
pub(crate) type RawTunnel = c_int;
pub(crate) type RawCommandPipe = c_int;

pub(crate) const LIBRARY: &str = if cfg!(target_vendor = "apple") {
    "libopenconnect.5.dylib"
} else {
    "libopenconnect.so.5"
};

/// The kernel gives such a socket room for only two packets otherwise.
const BUFFER: usize = 512 * 1024;

/// On a Mac, the library writes the kind of address in front of every packet,
/// the way the network adapters there want it.
const HEADER: usize = if cfg!(target_vendor = "apple") { 4 } else { 0 };
const HEADER_IPV4: [u8; 4] = [0, 0, 0, 2];
const HEADER_IPV6: [u8; 4] = [0, 0, 0, 30];

unsafe extern "C" {
    fn vsnprintf(out: *mut c_char, size: usize, format: *const c_char, args: VaList<'_>) -> c_int;
}

/// # Safety
/// `format` and `args` belong together, as in C.
pub(crate) unsafe fn print(buffer: &mut [u8], format: *const c_char, args: VaList<'_>) -> c_int {
    // SAFETY: promised by the caller, and the size is the real one. It always
    // ends with a zero.
    unsafe { vsnprintf(buffer.as_mut_ptr().cast(), buffer.len(), format, args) }
}

/// Homebrew puts the library in one of these.
pub(crate) fn library_folders() -> Vec<PathBuf> {
    ["/opt/homebrew", "/usr/local"]
        .map(|brew| Path::new(brew).join("opt/openconnect/lib"))
        .into()
}

/// The certificates that this Mac trusts, also those from a company. The
/// library itself only looks for the list of Homebrew, and most Macs have none.
#[cfg(target_vendor = "apple")]
pub(crate) fn trusted_certificates() -> Option<NamedTempFile> {
    use base64::Engine;

    let found = rustls_native_certs::load_native_certs().certs;
    if found.is_empty() {
        return None;
    }
    let mut file = NamedTempFile::new().ok()?;
    for certificate in found {
        let text = base64::engine::general_purpose::STANDARD.encode(certificate);
        writeln!(file, "-----BEGIN CERTIFICATE-----").ok()?;
        for line in text.as_bytes().chunks(64) {
            file.write_all(line)
                .and_then(|()| file.write_all(b"\n"))
                .ok()?;
        }
        writeln!(file, "-----END CERTIFICATE-----").ok()?;
    }
    file.flush().ok()?;
    Some(file)
}

/// # Safety
/// Loading runs the start code of the library.
pub(crate) unsafe fn load(path: &Path) -> Result<Dll, libloading::Error> {
    static XML: Once = Once::new();
    // SAFETY: promised by the caller.
    let dll = unsafe { Dll::new(path) }?;
    XML.call_once(|| {
        // Apple's libxml2 crashes when two threads use it for the first time at
        // the same moment, and OpenConnect does not prepare it.
        // SAFETY: that is the real type of the function, and it may be called
        // at any time.
        unsafe {
            if let Ok(prepare) = dll.get::<unsafe extern "C" fn()>(c"xmlInitParser") {
                prepare();
            }
        }
    });
    Ok(dll)
}

/// # Safety
/// `raw` is open, and the library closes it after the last use of the result.
pub(crate) unsafe fn command_pipe(raw: RawCommandPipe) -> Option<CommandPipe> {
    // SAFETY: promised by the caller.
    (raw >= 0).then(|| unsafe { File::from_raw_fd(raw) })
}

/// Gives our end of the tunnel to the library with `set`. Returns `None` when
/// the library did not take it, and otherwise what has to stay open.
pub(crate) fn hand_over(pipe: File, set: impl FnOnce(RawTunnel) -> c_int) -> Option<Option<File>> {
    // The library uses the pipe, but leaves closing it to us.
    (set(pipe.as_raw_fd()) == 0).then_some(Some(pipe))
}

/// # Safety
/// `socket` is open.
pub(crate) unsafe fn is_tcp(socket: c_int) -> bool {
    // SAFETY: promised by the caller.
    let socket = unsafe { BorrowedFd::borrow_raw(socket) };
    SockRef::from(&socket)
        .r#type()
        .is_ok_and(|kind| kind == Type::STREAM)
}

/// Returns our end and OpenConnect's end.
pub(crate) async fn pipe() -> io::Result<(UnixDatagram, File)> {
    let (ours, theirs) = StdDatagram::pair()?;
    for end in [&ours, &theirs] {
        let end = SockRef::from(end);
        end.set_send_buffer_size(BUFFER)?;
        end.set_recv_buffer_size(BUFFER)?;
    }
    ours.set_nonblocking(true)?;
    Ok((UnixDatagram::from_std(ours)?, OwnedFd::from(theirs).into()))
}

impl PacketPipe for UnixDatagram {
    const HEADER: usize = HEADER;

    async fn readable(&self) -> io::Result<()> {
        self.readable().await
    }

    async fn writable(&self) -> io::Result<()> {
        self.writable().await
    }

    fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        self.try_recv(buffer)
    }

    fn try_write(&self, packet: &[u8]) -> io::Result<usize> {
        self.try_send(packet)
    }

    fn write_header(packet: &[u8], header: &mut Vec<u8>) {
        if HEADER > 0 {
            let is_v6 = packet.first().is_some_and(|first| first >> 4 == 6);
            header.extend(if is_v6 { HEADER_IPV6 } else { HEADER_IPV4 });
        }
    }
}

#[cfg(all(test, target_vendor = "apple"))]
mod tests {
    use super::*;

    #[test]
    fn a_mac_trusts_the_usual_certificates() {
        let file = trusted_certificates().unwrap();
        let text = std::fs::read_to_string(file.path()).unwrap();
        let count = |line: &str| text.lines().filter(|found| *found == line).count();
        let certificates = count("-----BEGIN CERTIFICATE-----");
        assert!(certificates > 50, "{certificates}");
        assert_eq!(count("-----END CERTIFICATE-----"), certificates);
        assert!(text.lines().all(|line| line.len() <= 64));
    }
}
