//! The private pipe that carries the VPN's packets.
//!
//! OpenConnect gets one end in place of a network adapter. The other end feeds
//! the in-app network stack. Every message in the pipe is one IP packet.

use std::fs::{File, OpenOptions};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;

use harborterm_netstack::Link;
use tokio::net::windows::named_pipe::{NamedPipeServer, PipeMode, ServerOptions};
use tokio::sync::mpsc;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;
use windows_sys::Win32::System::Pipes::{PIPE_READMODE_MESSAGE, SetNamedPipeHandleState};

/// Larger than any packet a VPN can carry.
const LARGEST_PACKET: usize = 64 * 1024;
const PIPE_BUFFER: u32 = 512 * 1024;
const QUEUE: usize = 256;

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
#[allow(unsafe_code)]
fn read_whole_messages(pipe: &File) -> io::Result<()> {
    let mode = PIPE_READMODE_MESSAGE;
    // SAFETY: the handle is open for the whole call, `mode` outlives it, and
    // null is allowed for the two settings that we leave alone.
    let ok = unsafe {
        SetNamedPipeHandleState(
            pipe.as_raw_handle(),
            &mode,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Carries packets between the pipe and the stack until one of them closes.
pub(crate) fn carry(pipe: NamedPipeServer) -> Link {
    let (outbound, mut from_stack) = mpsc::channel::<Vec<u8>>(QUEUE);
    let (to_stack, inbound) = mpsc::channel(QUEUE);
    tokio::spawn(async move {
        let receive = async {
            let mut buffer = vec![0; LARGEST_PACKET];
            loop {
                pipe.readable().await?;
                match pipe.try_read(&mut buffer) {
                    Ok(0) => return Ok(()),
                    Ok(length) => {
                        if to_stack.send(buffer[..length].to_vec()).await.is_err() {
                            return Ok(());
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
        };
        let send = async {
            while let Some(packet) = from_stack.recv().await {
                loop {
                    pipe.writable().await?;
                    match pipe.try_write(&packet) {
                        Ok(_) => break,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) => return Err(error),
                    }
                }
            }
            Ok::<(), io::Error>(())
        };
        // Either end closing is the normal end of a session, and the pipe has
        // no other way to fail. The reason comes from OpenConnect.
        tokio::select! {
            _ = receive => {}
            _ = send => {}
        }
    });
    Link { outbound, inbound }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn packets_keep_their_edges_in_both_directions() {
        let (ours, mut theirs) = pipe().await.unwrap();
        let Link {
            outbound,
            mut inbound,
        } = carry(ours);

        for size in [20, 1400, 1] {
            outbound.send(vec![7; size]).await.unwrap();
        }
        let theirs = tokio::task::spawn_blocking(move || {
            let mut buffer = [0; 2000];
            let sizes: Vec<_> = (0..3).map(|_| theirs.read(&mut buffer).unwrap()).collect();
            assert_eq!(sizes, [20, 1400, 1]);
            for size in [1300, 40] {
                assert_eq!(theirs.write(&vec![9; size]).unwrap(), size);
            }
            theirs
        })
        .await
        .unwrap();
        assert_eq!(inbound.recv().await.unwrap(), vec![9; 1300]);
        assert_eq!(inbound.recv().await.unwrap(), vec![9; 40]);

        drop(theirs);
        let end = tokio::time::timeout(Duration::from_secs(2), inbound.recv()).await;
        assert_eq!(end.expect("the closed pipe went unnoticed"), None);
    }
}
