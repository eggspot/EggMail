use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};

use eggmail_core::listening::listen;
use tokio::net::TcpStream;

#[tokio::test]
async fn an_ipv6_wildcard_listener_also_takes_ipv4_clients() {
    let Ok(listener) = listen(SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0))) else {
        assert!(std::net::UdpSocket::bind((Ipv6Addr::LOCALHOST, 0)).is_err(), "IPv6 works on this machine");
        return;
    };
    let port = listener.local_addr().expect("a bound address").port();
    let client = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.expect("a connection");
    let (_, remote) = listener.accept().await.expect("the same connection");
    assert_eq!(remote.ip().to_canonical(), client.local_addr().expect("an address").ip());
}

#[tokio::test]
async fn a_port_in_use_is_an_error() {
    let first = listen(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))).expect("a free port");
    assert!(listen(first.local_addr().expect("a bound address")).is_err());
}
