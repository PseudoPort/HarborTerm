//! What the library needs from Windows.
#![allow(unsafe_code)]

use std::ffi::{VaList, c_char, c_int, c_void};
use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::net::TcpStream;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{
    AsRawHandle, BorrowedSocket, FromRawHandle, FromRawSocket, IntoRawHandle, RawSocket,
};
use std::path::{Path, PathBuf};
use std::ptr;

pub(crate) use libloading::os::windows::Library as Dll;
use libloading::os::windows::{LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32};
use socket2::{SockRef, Type};
use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
use windows_sys::Win32::System::Pipes::{PIPE_READMODE_MESSAGE, SetNamedPipeHandleState};

use super::PacketPipe;

/// The end of the library's command pipe that we write to.
pub(crate) type CommandPipe = TcpStream;
/// How the library takes our end of the tunnel.
pub(crate) type RawTunnel = isize;
pub(crate) type RawCommandPipe = RawSocket;

pub(crate) const LIBRARY: &str = "libopenconnect-5.dll";

const PIPE_BUFFER: u32 = 512 * 1024;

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

/// # Safety
/// `format` and `args` belong together, as in C.
pub(crate) unsafe fn print(buffer: &mut [u8], format: *const c_char, args: VaList<'_>) -> c_int {
    // SAFETY: promised by the caller, and the size is the real one. It always
    // ends with a zero.
    unsafe {
        __stdio_common_vsprintf(
            PRINTF_AS_IN_C99,
            buffer.as_mut_ptr().cast(),
            buffer.len(),
            format,
            ptr::null(),
            args,
        )
    }
}

/// There is no usual place for it on Windows.
pub(crate) fn library_folders() -> Vec<PathBuf> {
    Vec::new()
}

/// The library's own libraries must be in the same folder. Windows looks there
/// and in its system folder, and nowhere else.
///
/// # Safety
/// Loading runs the start code of the library.
pub(crate) unsafe fn load(path: &Path) -> Result<Dll, libloading::Error> {
    let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    // SAFETY: promised by the caller.
    unsafe { Dll::load_with_flags(path, flags) }
}

/// # Safety
/// `raw` is open, and the library closes it after the last use of the result.
pub(crate) unsafe fn command_pipe(raw: RawCommandPipe) -> Option<CommandPipe> {
    // SAFETY: promised by the caller.
    (raw != RawSocket::MAX).then(|| unsafe { TcpStream::from_raw_socket(raw) })
}

/// Gives our end of the tunnel to the library with `set`. Returns `None` when
/// the library did not take it, and otherwise what has to stay open.
pub(crate) fn hand_over(pipe: File, set: impl FnOnce(RawTunnel) -> c_int) -> Option<Option<File>> {
    // From here on, the library closes the pipe.
    let handle = pipe.into_raw_handle();
    if set(handle as isize) == 0 {
        return Some(None);
    }
    // SAFETY: the library did not take it, so it is still ours to close.
    drop(unsafe { File::from_raw_handle(handle) });
    None
}

/// # Safety
/// `socket` is open.
pub(crate) unsafe fn is_tcp(socket: c_int) -> bool {
    // SAFETY: promised by the caller. The library itself cuts the number down
    // to an int, and Windows keeps its sockets below that.
    let socket = unsafe { BorrowedSocket::borrow_raw(socket as RawSocket) };
    SockRef::from(&socket)
        .r#type()
        .is_ok_and(|kind| kind == Type::STREAM)
}

/// Returns our end and OpenConnect's end.
pub(crate) async fn pipe() -> io::Result<(NamedPipeServer, File)> {
    let name = format!(
        r"\\.\pipe\harborterm-{}-{:016x}",
        std::process::id(),
        RandomState::new().hash_one("tunnel"),
    );
    // One client only, and it must be the first pipe with this name. When
    // another program gets in between, our own open below fails.
    let ours = ServerOptions::new()
        .pipe_mode(PipeMode::Message)
        .first_pipe_instance(true)
        .reject_remote_clients(true)
        .max_instances(1)
        .in_buffer_size(PIPE_BUFFER)
        .out_buffer_size(PIPE_BUFFER)
        .create(&name)?;
    let theirs = OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_OVERLAPPED)
        .open(&name)?;
    read_whole_messages(&theirs)?;
    // Returns at once, and nothing arrives without it.
    ours.connect().await?;
    Ok((ours, theirs))
}

/// A new client reads a stream of bytes, which would glue packets together.
fn read_whole_messages(pipe: &File) -> io::Result<()> {
    let mode = PIPE_READMODE_MESSAGE;
    // SAFETY: the handle is open for the whole call, `mode` outlives it, and
    // null is allowed for the two settings that we leave alone.
    let ok =
        unsafe { SetNamedPipeHandleState(pipe.as_raw_handle(), &mode, ptr::null(), ptr::null()) };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

impl PacketPipe for NamedPipeServer {
    const HEADER: usize = 0;

    async fn readable(&self) -> io::Result<()> {
        self.readable().await
    }

    async fn writable(&self) -> io::Result<()> {
        self.writable().await
    }

    fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize> {
        self.try_read(buffer)
    }

    fn try_write(&self, packet: &[u8]) -> io::Result<usize> {
        self.try_write(packet)
    }

    fn write_header(_: &[u8], _: &mut Vec<u8>) {}
}
