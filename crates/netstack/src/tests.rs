use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use smoltcp::phy::ChecksumCapabilities;
use smoltcp::socket::tcp;
use smoltcp::wire::{IpProtocol, Ipv4Packet, Ipv4Repr, UdpPacket, UdpRepr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use super::*;

const US: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 1);
const SERVER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 2);

fn settings(address: Ipv4Addr) -> Settings {
    Settings {
        addresses: vec![address.into()],
        mtu: 1300,
        dns_servers: vec![SERVER.into()],
        domain: Some("corp.example".into()),
    }
}

/// Two stacks with a cable between them. The short queues make sure that a
/// full tunnel is part of every test.
fn pair() -> (Stack, Stack) {
    let (to_server, from_us) = mpsc::channel(4);
    let (to_us, from_server) = mpsc::channel(4);
    let us = Link {
        outbound: to_server,
        inbound: from_server,
    };
    let server = Link {
        outbound: to_us,
        inbound: from_us,
    };
    (
        Stack::start(settings(US), us).unwrap(),
        Stack::start(settings(SERVER), server).unwrap(),
    )
}

/// Our side only, so the test can read and write the packets.
fn alone() -> (Stack, mpsc::Receiver<Vec<u8>>, mpsc::Sender<Vec<u8>>) {
    let (outbound, sent) = mpsc::channel(16);
    let (deliver, inbound) = mpsc::channel(16);
    let stack = Stack::start(settings(US), Link { outbound, inbound }).unwrap();
    (stack, sent, deliver)
}

impl Stack {
    /// The app only calls out, so waiting for a call is for tests.
    fn listen(&self, port: u16) -> TcpStream {
        let mut socket = tcp::Socket::new(
            tcp::SocketBuffer::new(vec![0; 16 * 1024]),
            tcp::SocketBuffer::new(vec![0; 16 * 1024]),
        );
        socket.listen(port).unwrap();
        let handle = self.shared.lock().sockets.add(socket);
        TcpStream::new(self.shared.clone(), handle)
    }

    fn socket_count(&self) -> usize {
        self.shared.lock().sockets.iter().count()
    }
}

#[tokio::test]
async fn a_large_transfer_arrives_whole_in_both_directions() {
    let (us, server) = pair();
    let mut listener = server.listen(22);
    let echo = tokio::spawn(async move {
        listener.connected().await.unwrap();
        let (mut read, mut write) = tokio::io::split(listener);
        tokio::io::copy(&mut read, &mut write).await.unwrap();
        write.shutdown().await.unwrap();
    });

    let data: Vec<u8> = (0..2_000_000u32).map(|i| (i % 251) as u8).collect();
    let stream = us.connect((SERVER, 22).into()).await.unwrap();
    let (mut read, mut write) = tokio::io::split(stream);
    let sent = data.clone();
    let sender = tokio::spawn(async move {
        write.write_all(&sent).await.unwrap();
        write.shutdown().await.unwrap();
    });
    let mut received = Vec::new();
    timeout(Duration::from_secs(30), read.read_to_end(&mut received))
        .await
        .expect("the transfer got stuck")
        .unwrap();
    assert!(received == data, "the data changed on the way");
    sender.await.unwrap();
    echo.await.unwrap();
}

#[tokio::test]
async fn a_closed_port_refuses() {
    let (us, _server) = pair();
    let error = us.connect((SERVER, 23).into()).await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
}

#[tokio::test]
async fn a_lost_tunnel_ends_every_stream() {
    let (us, _sent, deliver) = alone();
    let connect = tokio::spawn({
        let us = us.clone();
        async move { us.connect((SERVER, 22).into()).await.map(drop) }
    });
    let lookup = tokio::spawn({
        let us = us.clone();
        async move { us.resolve("db1").await.map(drop) }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    drop(deliver);
    for waiting in [connect, lookup] {
        let error = timeout(Duration::from_secs(2), waiting)
            .await
            .expect("still waiting")
            .unwrap()
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotConnected);
    }
    assert!(us.is_closed());
    let error = us.connect((SERVER, 22).into()).await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotConnected);
}

#[tokio::test]
async fn dropped_streams_leave_nothing_behind() {
    let (us, server) = pair();
    let before = us.socket_count();
    let mut listener = server.listen(22);
    let stream = us.connect((SERVER, 22).into()).await.unwrap();
    listener.connected().await.unwrap();
    drop(stream);
    drop(listener);
    // A connect that nobody waits for any more must go as well.
    let (lonely, _sent, _deliver) = alone();
    let never = lonely.connect((SERVER, 22).into());
    assert!(timeout(Duration::from_millis(20), never).await.is_err());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.socket_count(), before);
    assert_eq!(lonely.socket_count(), before);
}

/// Answers one A query with `address`, or with "no such name".
fn dns_answer(packet: &[u8], address: Option<[u8; 4]>) -> (String, Vec<u8>) {
    let checksums = ChecksumCapabilities::default();
    let ip = Ipv4Packet::new_checked(packet).unwrap();
    let udp = UdpPacket::new_checked(ip.payload()).unwrap();
    let query = udp.payload();

    let mut name = Vec::new();
    let mut at = 12;
    while query[at] != 0 {
        let end = at + 1 + query[at] as usize;
        name.push(String::from_utf8_lossy(&query[at + 1..end]).into_owned());
        at = end;
    }

    let mut answer = query.to_vec();
    let code = if address.is_some() { 0 } else { 3 };
    answer[2..4].copy_from_slice(&[0x81, 0x80 | code]);
    if let Some(address) = address {
        answer[7] = 1;
        // Same name, type A, class IN, 60 seconds, 4 bytes
        answer.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
        answer.extend(address);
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
    (name.join("."), reply)
}

#[tokio::test]
async fn names_are_looked_up_inside_the_vpn() {
    let (us, mut sent, deliver) = alone();
    let server = tokio::spawn(async move {
        let mut asked = Vec::new();
        for address in [Some([192, 0, 2, 10]), None] {
            let (name, reply) = dns_answer(&sent.recv().await.unwrap(), address);
            asked.push(name);
            deliver.send(reply).await.unwrap();
        }
        // The tunnel stays open until the test ends.
        (asked, sent, deliver)
    });

    // The gateway's domain completes a short name.
    let found = us.resolve("db1").await.unwrap();
    assert_eq!(found, [IpAddr::from([192, 0, 2, 10])]);
    let error = us.resolve("nobody.corp.example").await.unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    let (asked, _sent, _deliver) = server.await.unwrap();
    assert_eq!(asked, ["db1.corp.example", "nobody.corp.example"]);

    // An address needs no name server.
    let found = us.resolve("192.0.2.9").await.unwrap();
    assert_eq!(found, [IpAddr::from([192, 0, 2, 9])]);
}
