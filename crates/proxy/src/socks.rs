//! The server side of SOCKS5 (RFC 1928), as far as programs use it: opening TCP
//! connections, without a password.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::Connect;

const VERSION: u8 = 5;
const NO_PASSWORD: u8 = 0;
const NO_WAY_TO_SIGN_IN: u8 = 0xff;
const OPEN: u8 = 1;

const DONE: u8 = 0;
const FAILED: u8 = 1;
const UNREACHABLE: u8 = 4;
const REFUSED: u8 = 5;
const UNKNOWN_COMMAND: u8 = 7;
const UNKNOWN_ADDRESS: u8 = 8;

/// A program knows what it wants, so it has to say it at once.
const PATIENCE: Duration = Duration::from_secs(10);

/// Finds out where the program wants to go, and connects.
pub async fn greet<C: Connect>(program: &mut TcpStream, connect: &C) -> io::Result<C::Stream> {
    let (host, port) = timeout(PATIENCE, read_request(program)).await??;
    match connect.connect(&host, port).await {
        Ok(far) => {
            answer(program, DONE).await?;
            Ok(far)
        }
        Err(error) => {
            let code = match error.kind() {
                io::ErrorKind::ConnectionRefused => REFUSED,
                io::ErrorKind::HostUnreachable
                | io::ErrorKind::NotFound
                | io::ErrorKind::TimedOut => UNREACHABLE,
                _ => FAILED,
            };
            refuse(program, code).await
        }
    }
}

async fn read_request(program: &mut TcpStream) -> io::Result<(String, u16)> {
    if program.read_u8().await? != VERSION {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut ways = vec![0; program.read_u8().await?.into()];
    program.read_exact(&mut ways).await?;
    if !ways.contains(&NO_PASSWORD) {
        program.write_all(&[VERSION, NO_WAY_TO_SIGN_IN]).await?;
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    program.write_all(&[VERSION, NO_PASSWORD]).await?;

    let [version, command, _, kind] = read(program).await?;
    if version != VERSION {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let host = match kind {
        1 => Ipv4Addr::from(read(program).await?).to_string(),
        3 => {
            let mut name = vec![0; program.read_u8().await?.into()];
            program.read_exact(&mut name).await?;
            String::from_utf8(name).map_err(|_| io::ErrorKind::InvalidData)?
        }
        4 => Ipv6Addr::from(read::<16>(program).await?).to_string(),
        _ => return refuse(program, UNKNOWN_ADDRESS).await,
    };
    let port = program.read_u16().await?;
    if command != OPEN {
        return refuse(program, UNKNOWN_COMMAND).await;
    }
    Ok((host, port))
}

async fn read<const N: usize>(program: &mut TcpStream) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    program.read_exact(&mut bytes).await?;
    Ok(bytes)
}

async fn answer(program: &mut TcpStream, code: u8) -> io::Result<()> {
    // Our own address on the way there. No program needs it.
    let nowhere = [1, 0, 0, 0, 0, 0, 0];
    let answer = [&[VERSION, code, 0], &nowhere[..]].concat();
    program.write_all(&answer).await
}

async fn refuse<T>(program: &mut TcpStream, code: u8) -> io::Result<T> {
    answer(program, code).await?;
    // Unread data would make the system take the answer back.
    program.shutdown().await?;
    let _ = timeout(PATIENCE, tokio::io::copy(program, &mut tokio::io::sink())).await;
    Err(io::ErrorKind::ConnectionAborted.into())
}
