use std::io;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::{Buf as _, BytesMut};
use eggmail_core::SystemClock;
use eggmail_smtp_protocol::{ParsedReply, Reply, parse_reply};
use eggmail_tls::{PeerVerifier, TlsRequirements, Transport, TrustStore};
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;

use crate::load::options::{Encryption, LoadOptions, Login};

const SERVER_NAME: &str = "load.test";
const HELLO: &[u8] = b"EHLO load.test\r\n";
const READ_BUFFER: usize = 8192;

#[derive(Debug)]
pub(crate) enum ClientError {
    Refused(Reply),
    Broken(io::Error),
}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Broken(error)
    }
}

pub(crate) struct Client {
    transport: Transport,
    unread: BytesMut,
}

pub(crate) fn tls_of_any_server() -> Result<Arc<ClientConfig>, rustls::Error> {
    let trust = TrustStore::new(RootCertStore::empty());
    let verifier = PeerVerifier::new(TlsRequirements::encrypted(SERVER_NAME), trust, Arc::new(SystemClock));
    verifier.client_config().map(Arc::new)
}

impl Client {
    pub(crate) async fn connect(options: &LoadOptions, tls: &Arc<ClientConfig>) -> Result<Self, ClientError> {
        let stream = TcpStream::connect((options.host.as_str(), options.port)).await?;
        stream.set_nodelay(true)?;
        let mut client =
            Self { transport: Transport::Plain(stream), unread: BytesMut::with_capacity(READ_BUFFER) };
        if options.encryption == Encryption::Implicit {
            client.encrypt(tls).await?;
        }

        client.expect(220).await?;
        client.command(HELLO, 250).await?;
        if options.encryption == Encryption::StartTls {
            client.command(b"STARTTLS\r\n", 220).await?;
            client.encrypt(tls).await?;
            client.command(HELLO, 250).await?;
        }

        if let Some(login) = &options.login {
            client.command(authentication(login).as_bytes(), 235).await?;
        }

        Ok(client)
    }

    pub(crate) async fn send(&mut self, bytes: &[u8]) -> Result<(), ClientError> {
        Ok(self.transport.write(bytes).await?)
    }

    pub(crate) async fn command(&mut self, line: &[u8], code: u16) -> Result<Reply, ClientError> {
        self.send(line).await?;
        self.expect(code).await
    }

    pub(crate) async fn expect(&mut self, code: u16) -> Result<Reply, ClientError> {
        let reply = self.read_reply().await?;
        if reply.code() == code { Ok(reply) } else { Err(ClientError::Refused(reply)) }
    }

    async fn encrypt(&mut self, tls: &Arc<ClientConfig>) -> io::Result<()> {
        self.unread.clear();
        self.transport.start_tls(Arc::clone(tls), SERVER_NAME).await?;
        Ok(())
    }

    async fn read_reply(&mut self) -> io::Result<Reply> {
        loop {
            match parse_reply(&self.unread) {
                ParsedReply::Complete { reply, consumed } => {
                    self.unread.advance(consumed);
                    return Ok(reply);
                }
                ParsedReply::Invalid => return Err(io::ErrorKind::InvalidData.into()),
                ParsedReply::NeedsMore => {
                    if self.transport.read(&mut self.unread).await? == 0 {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                }
            }
        }
    }
}

fn authentication(login: &Login) -> String {
    let Login { user, password } = login;
    format!("AUTH PLAIN {}\r\n", STANDARD.encode(format!("\0{user}\0{password}")))
}
