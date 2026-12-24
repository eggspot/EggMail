use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use tokio::net::TcpStream;
use tokio::time::timeout;

const TIME_TO_SEND: Duration = Duration::from_secs(10);
const SIGNATURE: &[u8; 12] = b"\r\n\r\n\0\r\nQUIT\n";
const TEXT_START: &[u8] = b"PROXY ";
const LONGEST_LINE: usize = 107;
const LONGEST_BLOCK: usize = 4096;
const VERSION_2_LOCAL: u8 = 0x20;
const VERSION_2_PROXY: u8 = 0x21;
const TCP_OVER_IPV4: u8 = 0x11;
const TCP_OVER_IPV6: u8 = 0x21;

pub async fn client_behind(stream: &TcpStream, proxy: SocketAddr) -> io::Result<SocketAddr> {
    let client = timeout(TIME_TO_SEND, read_header(stream)).await.map_err(|_| io::ErrorKind::TimedOut)??;
    Ok(client.unwrap_or(proxy))
}

async fn read_header(stream: &TcpStream) -> io::Result<Option<SocketAddr>> {
    let mut start = [0; SIGNATURE.len()];
    read_exact(stream, &mut start).await?;
    if start == *SIGNATURE {
        return read_block(stream).await;
    }

    if !start.starts_with(TEXT_START) {
        return Err(malformed());
    }

    let mut line = start.to_vec();
    while !line.ends_with(b"\r\n") {
        if line.len() >= LONGEST_LINE {
            return Err(malformed());
        }

        let mut next = [0];
        read_exact(stream, &mut next).await?;
        line.push(next[0]);
    }

    client_in_line(&line)
}

async fn read_block(stream: &TcpStream) -> io::Result<Option<SocketAddr>> {
    let mut head = [0; 4];
    read_exact(stream, &mut head).await?;
    let length = usize::from(u16::from_be_bytes([head[2], head[3]]));
    if length > LONGEST_BLOCK {
        return Err(malformed());
    }

    let mut block = vec![0; length];
    read_exact(stream, &mut block).await?;
    client_in_block(head[0], head[1], &block)
}

pub fn client_in_line(line: &[u8]) -> io::Result<Option<SocketAddr>> {
    let text = std::str::from_utf8(line).map_err(|_| malformed())?;
    let text = text.strip_suffix("\r\n").and_then(|text| text.strip_prefix("PROXY ")).ok_or_else(malformed)?;
    let mut words = text.split(' ');
    let is_ipv4 = match words.next() {
        Some("UNKNOWN") => return Ok(None),
        Some("TCP4") => true,
        Some("TCP6") => false,
        _ => return Err(malformed()),
    };
    let (Some(client), Some(_), Some(port), Some(_), None) =
        (words.next(), words.next(), words.next(), words.next(), words.next())
    else {
        return Err(malformed());
    };
    let client: IpAddr = client.parse().map_err(|_| malformed())?;
    let port = port.parse().map_err(|_| malformed())?;
    if client.is_ipv4() == is_ipv4 { Ok(Some(SocketAddr::new(client, port))) } else { Err(malformed()) }
}

pub fn client_in_block(version_and_command: u8, family: u8, block: &[u8]) -> io::Result<Option<SocketAddr>> {
    match (version_and_command, family) {
        (VERSION_2_LOCAL, _) => Ok(None),
        (VERSION_2_PROXY, TCP_OVER_IPV4) => {
            let address: [u8; 4] = part(block, 0)?;
            let port: [u8; 2] = part(block, 8)?;
            Ok(Some((Ipv4Addr::from(address), u16::from_be_bytes(port)).into()))
        }
        (VERSION_2_PROXY, TCP_OVER_IPV6) => {
            let address: [u8; 16] = part(block, 0)?;
            let port: [u8; 2] = part(block, 32)?;
            Ok(Some((Ipv6Addr::from(address), u16::from_be_bytes(port)).into()))
        }
        _ => Err(malformed()),
    }
}

fn part<const N: usize>(block: &[u8], start: usize) -> io::Result<[u8; N]> {
    block.get(start..start + N).and_then(|bytes| bytes.try_into().ok()).ok_or_else(malformed)
}

async fn read_exact(stream: &TcpStream, mut buffer: &mut [u8]) -> io::Result<()> {
    while !buffer.is_empty() {
        stream.readable().await?;
        match stream.try_read(buffer) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => buffer = &mut buffer[count..],
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
            Err(error) => return Err(error),
        }
    }

    Ok(())
}

fn malformed() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the connection does not start with a PROXY header")
}
