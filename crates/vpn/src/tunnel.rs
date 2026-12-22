//! The private pipe that carries the VPN's packets.
//!
//! OpenConnect gets one end in place of a network adapter. The other end feeds
//! the in-app network stack. Every message in the pipe is one IP packet.

use std::io;
use std::time::Duration;

use harborterm_netstack::Link;
use tokio::sync::mpsc;

use crate::system::PacketPipe;

/// Larger than any packet a VPN can carry.
const LARGEST_PACKET: usize = 64 * 1024;
const QUEUE: usize = 256;
/// A full pipe on a Mac says that it is ready, and then takes nothing.
const FULL: Duration = Duration::from_millis(1);

/// Carries packets between the pipe and the stack until one of them closes or
/// the session has ended. A Mac does not say that the other end is closed.
pub(crate) fn carry<P: PacketPipe>(
    pipe: P,
    ended: impl Future<Output = ()> + Send + 'static,
) -> Link {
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
                        let packet = buffer[..length].get(P::HEADER..).unwrap_or_default();
                        if to_stack.send(packet.to_vec()).await.is_err() {
                            return Ok(());
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
        };
        let send = async {
            let mut message = Vec::new();
            while let Some(packet) = from_stack.recv().await {
                message.clear();
                P::write_header(&packet, &mut message);
                message.extend(packet);
                loop {
                    pipe.writable().await?;
                    match pipe.try_write(&message) {
                        Ok(_) => break,
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                        Err(error) if is_full(&error) => tokio::time::sleep(FULL).await,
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
            () = ended => {}
        }
    });
    Link { outbound, inbound }
}

fn is_full(error: &io::Error) -> bool {
    const ENOBUFS: i32 = if cfg!(target_vendor = "apple") {
        55
    } else {
        105
    };
    cfg!(unix) && error.raw_os_error() == Some(ENOBUFS)
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::{Read, Write};
    use std::time::Duration;

    use super::*;
    use crate::system::pipe;

    /// The library's end, on either system.
    fn framed<P: PacketPipe>(_: &P, packet: &[u8]) -> Vec<u8> {
        let mut message = Vec::new();
        P::write_header(packet, &mut message);
        message.extend(packet);
        message
    }

    fn write_whole(pipe: &mut File, message: &[u8]) {
        assert_eq!(pipe.write(message).unwrap(), message.len());
    }

    #[tokio::test]
    async fn packets_keep_their_edges_in_both_directions() {
        let (ours, mut theirs) = pipe().await.unwrap();
        // The first half byte is the version of IP.
        let sent = [20, 1400, 1].map(|size| vec![0x45; size]);
        let expected = sent.clone().map(|packet| framed(&ours, &packet));
        let received = [vec![0x45; 1300], vec![0x60; 40]];
        let answers = received.clone().map(|packet| framed(&ours, &packet));
        let (session, ended) = tokio::sync::oneshot::channel::<()>();
        let Link {
            outbound,
            mut inbound,
        } = carry(ours, async { drop(ended.await) });

        for packet in sent {
            outbound.send(packet).await.unwrap();
        }
        let theirs = tokio::task::spawn_blocking(move || {
            let mut buffer = [0; 2000];
            for expected in expected {
                let length = theirs.read(&mut buffer).unwrap();
                assert_eq!(buffer[..length], expected);
            }
            for answer in answers {
                write_whole(&mut theirs, &answer);
            }
            theirs
        })
        .await
        .unwrap();
        for expected in received {
            assert_eq!(inbound.recv().await.unwrap(), expected);
        }

        drop((session, theirs));
        let end = tokio::time::timeout(Duration::from_secs(2), inbound.recv()).await;
        assert_eq!(end.expect("the closed pipe went unnoticed"), None);
    }

    #[tokio::test]
    async fn a_full_pipe_loses_nothing() {
        const COUNT: usize = 5000;
        let (ours, mut theirs) = pipe().await.unwrap();
        let header = framed(&ours, &[]).len();
        let Link { outbound, .. } = carry(ours, std::future::pending());
        let reader = tokio::task::spawn_blocking(move || {
            // Long enough for the pipe to fill up.
            std::thread::sleep(Duration::from_millis(100));
            let mut buffer = [0; 2000];
            for number in 0..COUNT {
                let length = theirs.read(&mut buffer).unwrap();
                assert_eq!(length, header + 1300);
                assert_eq!(buffer[header..header + 8], (number as u64).to_be_bytes());
            }
        });
        for number in 0..COUNT {
            let mut packet = vec![0; 1300];
            packet[..8].copy_from_slice(&(number as u64).to_be_bytes());
            outbound.send(packet).await.unwrap();
        }
        reader.await.unwrap();
    }
}
