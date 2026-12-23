use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use eggmail_smtp_protocol::{Capabilities, ParsedReply, Reply, parse_reply};
use rustls::pki_types::ServerName;
use rustls::version::{TLS12, TLS13};
use rustls::{CipherSuite, ProtocolVersion, SupportedProtocolVersion};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;

use crate::localhost_tls::LocalhostTls;

const PATIENCE: Duration = Duration::from_secs(30);

trait Transport: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> Transport for T {}

pub struct RawSmtpClient {
    transport: Option<Box<dyn Transport>>,
    unread: Vec<u8>,
}

impl RawSmtpClient {
    pub async fn connect(address: SocketAddr) -> Self {
        Self::try_connect(address).await.expect("a connection")
    }

    pub async fn try_connect(address: SocketAddr) -> io::Result<Self> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        Ok(Self { transport: Some(Box::new(stream)), unread: Vec::new() })
    }

    pub async fn start_tls(&mut self) -> io::Result<(ProtocolVersion, CipherSuite)> {
        self.start_tls_with(&[&TLS13, &TLS12]).await
    }

    pub async fn start_tls_with(
        &mut self,
        versions: &[&'static SupportedProtocolVersion],
    ) -> io::Result<(ProtocolVersion, CipherSuite)> {
        let transport = self.transport.take().expect("an open transport");
        let connector = TlsConnector::from(LocalhostTls::shared().client_config(versions));
        let name = ServerName::try_from("localhost").expect("a host name");
        let stream = timeout(PATIENCE, connector.connect(name, transport)).await??;
        let connection = stream.get_ref().1;
        let version = connection.protocol_version().expect("a finished handshake");
        let cipher_suite = connection.negotiated_cipher_suite().expect("a finished handshake").suite();
        self.transport = Some(Box::new(stream));
        self.unread.clear();
        Ok((version, cipher_suite))
    }

    pub async fn try_send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let transport = self.transport.as_mut().expect("an open transport");
        transport.write_all(bytes).await?;
        transport.flush().await
    }

    pub async fn send(&mut self, text: &str) {
        self.try_send(text.as_bytes()).await.expect("the server reads");
    }

    pub async fn stop_sending(&mut self) {
        let _ = self.transport.as_mut().expect("an open transport").shutdown().await;
    }

    async fn read_more(&mut self) -> bool {
        let transport = self.transport.as_mut().expect("an open transport");
        matches!(transport.read_buf(&mut self.unread).await, Ok(length) if length > 0)
    }

    pub async fn read_reply(&mut self) -> Option<Reply> {
        timeout(PATIENCE, self.next_reply()).await.expect("a reply or the end of the connection")
    }

    pub async fn read_reply_within(&mut self, limit: Duration) -> Option<Reply> {
        timeout(limit, self.next_reply()).await.ok().flatten()
    }

    async fn next_reply(&mut self) -> Option<Reply> {
        loop {
            match parse_reply(&self.unread) {
                ParsedReply::Complete { reply, consumed } => {
                    self.unread.drain(..consumed);
                    return Some(reply);
                }
                ParsedReply::Invalid => panic!("not a reply: {}", String::from_utf8_lossy(&self.unread)),
                ParsedReply::NeedsMore => {
                    if !self.read_more().await {
                        return None;
                    }
                }
            }
        }
    }

    pub async fn expect(&mut self, code: u16) -> Reply {
        let reply = self.read_reply().await.unwrap_or_else(|| panic!("closed instead of {code}"));
        assert_eq!(reply.code(), code, "{reply}");
        reply
    }

    pub async fn expect_each(&mut self, codes: &[u16]) {
        for code in codes {
            self.expect(*code).await;
        }
    }

    pub async fn command(&mut self, line: &str, code: u16) -> Reply {
        self.send(&format!("{line}\r\n")).await;
        self.expect(code).await
    }

    pub async fn ehlo(&mut self) -> Capabilities {
        let reply = self.command("EHLO client.test", 250).await;
        Capabilities::parse(reply.lines().skip(1))
    }

    pub async fn begin_message(&mut self, sender: &str, recipients: &[&str]) {
        self.command(&format!("MAIL FROM:<{sender}>"), 250).await;
        for recipient in recipients {
            self.command(&format!("RCPT TO:<{recipient}>"), 250).await;
        }
    }

    pub async fn begin_data(&mut self) {
        self.begin_message("a@sender.test", &["b@example.org"]).await;
        self.command("DATA", 354).await;
    }

    pub async fn send_message(&mut self, body: &str) -> Reply {
        self.begin_data().await;
        self.send(&format!("{body}.\r\n")).await;
        self.read_reply().await.expect("a reply to the message")
    }

    pub async fn expect_close(&mut self) {
        let closing = async { while self.read_more().await {} };
        timeout(PATIENCE, closing).await.expect("the server closes the connection");
    }

    pub async fn read_until_close(&mut self) -> Vec<u8> {
        self.expect_close().await;
        std::mem::take(&mut self.unread)
    }

    pub async fn read_text_until(&mut self, marker: &str) {
        let reading = async {
            while !String::from_utf8_lossy(&self.unread).contains(marker) {
                assert!(self.read_more().await, "closed while waiting for {marker}");
            }
        };
        timeout(PATIENCE, reading).await.expect("the expected text");
        self.unread.clear();
    }

    pub async fn read_bytes(&mut self) -> Vec<u8> {
        let _ = timeout(PATIENCE, self.read_more()).await;
        std::mem::take(&mut self.unread)
    }
}
