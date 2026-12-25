use std::net::SocketAddr;

use eggmail_core::proxy_header::{client_in_block, client_in_line};

pub(crate) fn run(input: &[u8]) {
    if let Ok(Some(client)) = client_in_line(input) {
        assert_eq!(client_in_line(line_for(client).as_bytes()).ok(), Some(Some(client)), "another client is read back");
    }

    if let [version_and_command, family, block @ ..] = input
        && let Ok(Some(client)) = client_in_block(*version_and_command, *family, block)
    {
        let port = client.port().to_be_bytes();
        assert!(block.windows(2).any(|pair| pair == port), "the port is not one of the header");
    }
}

fn line_for(client: SocketAddr) -> String {
    let (family, server) = if client.is_ipv4() { ("TCP4", "192.0.2.1") } else { ("TCP6", "2001:db8::1") };
    format!("PROXY {family} {} {server} {} 25\r\n", client.ip(), client.port())
}
