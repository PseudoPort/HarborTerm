//! The differences between the systems, all in one place.

use std::io;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
pub(crate) use unix::*;
#[cfg(windows)]
pub(crate) use windows::*;

/// Our end of the tunnel. Every message in it is one IP packet.
pub(crate) trait PacketPipe: Send + Sync + 'static {
    /// The library puts this many bytes in front of every packet.
    const HEADER: usize;

    fn readable(&self) -> impl Future<Output = io::Result<()>> + Send;
    fn writable(&self) -> impl Future<Output = io::Result<()>> + Send;
    fn try_read(&self, buffer: &mut [u8]) -> io::Result<usize>;
    fn try_write(&self, packet: &[u8]) -> io::Result<usize>;
    fn write_header(packet: &[u8], header: &mut Vec<u8>);
}
