use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::time::timeout;

use super::server::answer_name;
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

/// Two stacks with a tunnel between them that loses everything while `works` is
/// false.
fn pair_with_a_tunnel() -> (Stack, Stack, watch::Sender<bool>) {
    let works = watch::Sender::new(true);
    let direction = || {
        let (outbound, mut sent) = mpsc::channel(64);
        let (deliver, inbound) = mpsc::channel(64);
        let works = works.subscribe();
        tokio::spawn(async move {
            while let Some(packet) = sent.recv().await {
                if *works.borrow() && deliver.send(packet).await.is_err() {
                    break;
                }
            }
        });
        (outbound, inbound)
    };
    let (to_server, from_us) = direction();
    let (to_us, from_server) = direction();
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
        works,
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

#[tokio::test]
async fn names_are_looked_up_inside_the_vpn() {
    let (us, mut sent, deliver) = alone();
    let server = tokio::spawn(async move {
        let mut asked = Vec::new();
        for address in [Some([192, 0, 2, 10].into()), None] {
            let find = |name: &str| {
                asked.push(name.to_owned());
                address
            };
            let reply = answer_name(&sent.recv().await.unwrap(), find).unwrap();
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

#[tokio::test]
async fn a_stream_goes_on_as_soon_as_the_tunnel_is_back() {
    let (us, server, works) = pair_with_a_tunnel();
    let mut listener = server.listen(22);
    let mut stream = us.connect((SERVER, 22).into()).await.unwrap();
    listener.connected().await.unwrap();

    works.send_replace(false);
    stream.write_all(b"typed too early").await.unwrap();
    // The wait between two tries doubles, so the next one is 4 seconds away.
    tokio::time::sleep(Duration::from_millis(3200)).await;
    us.pause();
    works.send_replace(true);
    us.resume();

    let mut text = [0; 15];
    timeout(Duration::from_millis(500), listener.read_exact(&mut text))
        .await
        .expect("it still waits")
        .unwrap();
    assert_eq!(&text, b"typed too early");
}

#[tokio::test]
async fn silence_ends_a_stream_only_while_the_tunnel_works() {
    let (us, server, works) = pair_with_a_tunnel();
    let mut listener = server.listen(22);
    let mut stream = us.connect((SERVER, 22).into()).await.unwrap();
    listener.connected().await.unwrap();

    // A quiet stream may stay quiet.
    let later = |time| us.shared.lock().clock.skip(time);
    later(Duration::from_secs(3600));
    us.shared.changed();
    tokio::time::sleep(Duration::from_millis(50)).await;
    works.send_replace(false);
    stream.write_all(b"hello").await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;

    us.pause();
    later(Duration::from_secs(3600));
    us.shared.changed();
    let mut buffer = [0; 1];
    let wait = Duration::from_millis(100);
    assert!(timeout(wait, stream.read(&mut buffer)).await.is_err());

    us.resume();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(timeout(wait, stream.read(&mut buffer)).await.is_err());
    for _ in 0..3 {
        later(Duration::from_secs(60));
        us.shared.changed();
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let error = timeout(wait, stream.read(&mut buffer))
        .await
        .expect("it waits forever")
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionReset);
}
