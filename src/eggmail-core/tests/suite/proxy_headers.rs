use std::io::Write;
use std::net::{SocketAddr, TcpStream as StdStream};

use eggmail_core::proxy_header::{client_behind, client_in_block, client_in_line};
use tokio::net::TcpListener;

const SIGNATURE: &[u8] = b"\r\n\r\n\0\r\nQUIT\n";

async fn received(sent: &[u8]) -> (std::io::Result<SocketAddr>, SocketAddr, Vec<u8>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("the connection works");
    let mut client =
        StdStream::connect(listener.local_addr().expect("the connection works")).expect("the connection works");
    client.write_all(sent).expect("the connection works");
    drop(client);
    let (stream, proxy) = listener.accept().await.expect("the connection works");
    let found = client_behind(&stream, proxy).await;
    let mut rest = vec![0; 64];
    stream.readable().await.expect("the connection works");
    let count = stream.try_read(&mut rest).unwrap_or(0);
    rest.truncate(count);
    (found, proxy, rest)
}

#[tokio::test]
async fn both_versions_name_the_client_and_leave_the_rest_alone() {
    let (client, _, rest) = received(b"PROXY TCP4 192.0.2.7 198.51.100.1 4000 25\r\nEHLO a\r\n").await;
    assert_eq!((client.unwrap(), rest.as_slice()), ("192.0.2.7:4000".parse().unwrap(), b"EHLO a\r\n".as_slice()));

    let mut block = SIGNATURE.to_vec();
    block.extend([0x21, 0x11, 0, 15, 192, 0, 2, 7, 198, 51, 100, 1, 0x0f, 0xa0, 0, 25, 4, 0, 0]);
    block.extend(b"EHLO a\r\n");
    let (client, _, rest) = received(&block).await;
    assert_eq!((client.unwrap(), rest.as_slice()), ("192.0.2.7:4000".parse().unwrap(), b"EHLO a\r\n".as_slice()));
}

#[tokio::test]
async fn a_health_check_of_the_proxy_counts_as_the_proxy() {
    let (client, proxy, _) = received(b"PROXY UNKNOWN\r\n").await;
    assert_eq!(client.unwrap(), proxy);

    let (client, proxy, _) = received(&[SIGNATURE, &[0x20, 0, 0, 0]].concat()).await;
    assert_eq!(client.unwrap(), proxy);
}

#[tokio::test]
async fn a_connection_without_the_header_is_refused() {
    for sent in [b"EHLO mail.example.com\r\n".as_slice(), b"PROXY", b""] {
        assert!(received(sent).await.0.is_err(), "{sent:?}");
    }
}

#[test]
fn an_ipv6_client_is_read_from_both_versions() {
    let expected: SocketAddr = "[2001:db8::7]:4000".parse().unwrap();
    assert_eq!(client_in_line(b"PROXY TCP6 2001:db8::7 2001:db8::1 4000 993\r\n").unwrap(), Some(expected));

    let mut block = vec![0; 36];
    block[..16].copy_from_slice(&"2001:db8::7".parse::<std::net::Ipv6Addr>().unwrap().octets());
    block[32..34].copy_from_slice(&4000_u16.to_be_bytes());
    assert_eq!(client_in_block(0x21, 0x21, &block).unwrap(), Some(expected));
}

#[test]
fn malformed_headers_name_nobody() {
    for line in [
        b"PROXY TCP4 2001:db8::7 2001:db8::1 1 2\r\n".as_slice(),
        b"PROXY TCP4 192.0.2.7 198.51.100.1 70000 25\r\n",
        b"PROXY TCP4 192.0.2.7 198.51.100.1 4000\r\n",
        b"PROXY TCP4 192.0.2.7 198.51.100.1 4000 25 x\r\n",
        b"PROXY UDP4 192.0.2.7 198.51.100.1 4000 25\r\n",
        b"PROXY \xff\r\n",
    ] {
        assert!(client_in_line(line).is_err(), "{line:?}");
    }

    for (command, family, length) in [(0x11, 0x11, 12), (0x21, 0x11, 9), (0x21, 0x21, 33), (0x21, 0x31, 216)] {
        assert!(client_in_block(command, family, &vec![0; length]).is_err(), "{command:x} {family:x}");
    }
}
