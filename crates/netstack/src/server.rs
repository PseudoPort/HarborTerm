//! The other end of a tunnel, for tests. The app itself only calls out.

use std::net::Ipv4Addr;

use smoltcp::phy::ChecksumCapabilities;
use smoltcp::socket::tcp;
use smoltcp::wire::{IpProtocol, Ipv4Packet, Ipv4Repr, UdpPacket, UdpRepr};

use crate::{Stack, TcpStream};

const BUFFER_SIZE: usize = 64 * 1024;

impl Stack {
    /// Waits for one connection. The stream works once it is `connected`.
    pub fn listen(&self, port: u16) -> TcpStream {
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; BUFFER_SIZE]),
            tcp::SocketBuffer::new(vec![0; BUFFER_SIZE]),
        );
        socket.set_nagle_enabled(false);
        // Port 0 is the only one that it refuses.
        let _ = socket.listen(port);
        let handle = self.shared.lock().sockets.add(socket);
        TcpStream::new(self.shared.clone(), handle)
    }
}

/// Answers a packet with a question for the address of a name. `None` when the
/// packet is something else.
pub fn answer_name(packet: &[u8], find: impl FnOnce(&str) -> Option<Ipv4Addr>) -> Option<Vec<u8>> {
    const DNS_PORT: u16 = 53;
    const TYPE_A: [u8; 2] = [0, 1];

    let checksums = ChecksumCapabilities::default();
    let ip = Ipv4Packet::new_checked(packet).ok()?;
    if ip.next_header() != IpProtocol::Udp {
        return None;
    }
    let udp = UdpPacket::new_checked(ip.payload()).ok()?;
    if udp.dst_port() != DNS_PORT {
        return None;
    }
    let query = udp.payload();

    let mut name = Vec::new();
    let mut at = 12;
    loop {
        let length = usize::from(*query.get(at)?);
        if length == 0 {
            break;
        }
        name.push(String::from_utf8_lossy(query.get(at + 1..=at + length)?).into_owned());
        at += 1 + length;
    }
    let question_end = at + 5;
    let kind = query.get(at + 1..at + 3)?;
    let found = find(&name.join("."));

    let mut answer = query.get(..question_end)?.to_vec();
    let code = if found.is_some() { 0 } else { 3 };
    answer[2..4].copy_from_slice(&[0x81, 0x80 | code]);
    // One question, and no answers yet.
    answer[4..12].copy_from_slice(&[0, 1, 0, 0, 0, 0, 0, 0]);
    if let Some(address) = found.filter(|_| kind == TYPE_A) {
        answer[7] = 1;
        // Same name, type A, class IN, 60 seconds, 4 bytes
        answer.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        answer.extend(address.octets());
    }

    let udp_repr = UdpRepr {
        src_port: udp.dst_port(),
        dst_port: udp.src_port(),
    };
    let ip_repr = Ipv4Repr {
        src_addr: ip.dst_addr(),
        dst_addr: ip.src_addr(),
        next_header: IpProtocol::Udp,
        payload_len: udp_repr.header_len() + answer.len(),
        hop_limit: 64,
    };
    let mut reply = vec![0; ip_repr.buffer_len() + ip_repr.payload_len];
    let mut out = Ipv4Packet::new_unchecked(&mut reply);
    ip_repr.emit(&mut out, &checksums);
    udp_repr.emit(
        &mut UdpPacket::new_unchecked(out.payload_mut()),
        &ip_repr.src_addr.into(),
        &ip_repr.dst_addr.into(),
        answer.len(),
        |buffer| buffer.copy_from_slice(&answer),
        &checksums,
    );
    Some(reply)
}
