use std::io;
use std::net::SocketAddr;
use std::time::Duration;

use rustls::pki_types::ServerName;
use rustls::version::{TLS12, TLS13};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::localhost_tls::LocalhostTls;

const PATIENCE: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImapAnswer {
    pub untagged: Vec<String>,
    pub status: String,
}

impl ImapAnswer {
    pub fn is_ok(&self) -> bool {
        self.status.starts_with("OK")
    }

    pub fn lines_with(&self, text: &str) -> Vec<&str> {
        self.untagged.iter().map(String::as_str).filter(|line| line.contains(text)).collect()
    }

    pub fn only(&self) -> &str {
        match self.untagged.as_slice() {
            [line] => line,
            lines => panic!("not one line: {lines:?} {}", self.status),
        }
    }
}

pub struct RawImapClient {
    stream: TlsStream<TcpStream>,
    unread: Vec<u8>,
    commands: usize,
}

impl RawImapClient {
    pub async fn try_connect(address: SocketAddr) -> io::Result<Self> {
        let stream = TcpStream::connect(address).await?;
        stream.set_nodelay(true)?;
        let connector = TlsConnector::from(LocalhostTls::shared().client_config(&[&TLS13, &TLS12]));
        let name = ServerName::try_from("localhost").expect("a host name");
        let stream = timeout(PATIENCE, connector.connect(name, stream)).await??;
        Ok(Self { stream, unread: Vec::new(), commands: 0 })
    }

    pub async fn connect(address: SocketAddr) -> Self {
        let mut client = Self::try_connect(address).await.expect("an encrypted connection");
        let greeting = client.line().await;
        assert!(greeting.starts_with("* OK"), "{greeting}");
        client
    }

    pub async fn signed_in(address: SocketAddr, user_name: &str, password: &str) -> Self {
        let mut client = Self::connect(address).await;
        client.ok(&format!("LOGIN \"{user_name}\" \"{password}\"")).await;
        client
    }

    pub fn into_stream(self) -> TlsStream<TcpStream> {
        assert!(self.unread.is_empty(), "the server said more than its greeting");
        self.stream
    }

    pub async fn try_send(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes).await?;
        self.stream.flush().await
    }

    pub async fn send(&mut self, text: &str) {
        self.try_send(text.as_bytes()).await.expect("the server reads");
    }

    pub async fn stop_sending(&mut self) {
        let _ = self.stream.shutdown().await;
    }

    async fn read_more(&mut self) -> bool {
        matches!(self.stream.read_buf(&mut self.unread).await, Ok(length) if length > 0)
    }

    fn take_line(&mut self) -> Option<String> {
        let mut searched = 0;
        loop {
            let end = searched + memchr::memmem::find(self.unread.get(searched..)?, b"\r\n")?;
            let line_end = end + 2;
            match literal_size(&self.unread[searched..end]) {
                Some(size) => searched = line_end + size,
                None => {
                    let line: Vec<u8> = self.unread.drain(..line_end).collect();
                    return Some(String::from_utf8_lossy(&line[..end]).into_owned());
                }
            }
        }
    }

    pub async fn try_line(&mut self) -> Option<String> {
        let reading = async {
            loop {
                if let Some(line) = self.take_line() {
                    return Some(line);
                }

                if !self.read_more().await {
                    return None;
                }
            }
        };
        timeout(PATIENCE, reading).await.expect("a line or the end of the connection")
    }

    pub async fn line(&mut self) -> String {
        self.try_line().await.expect("a line before the end of the connection")
    }

    pub async fn start(&mut self, command: &str) -> String {
        self.commands += 1;
        let tag = format!("c{}", self.commands);
        self.send(&format!("{tag} {command}\r\n")).await;
        tag
    }

    pub async fn finish(&mut self, tag: &str) -> ImapAnswer {
        let mut untagged = Vec::new();
        loop {
            let line = self.line().await;
            match line.strip_prefix(tag).and_then(|rest| rest.strip_prefix(' ')) {
                Some(status) => return ImapAnswer { untagged, status: status.to_owned() },
                None => untagged.push(line),
            }
        }
    }

    pub async fn command(&mut self, command: &str) -> ImapAnswer {
        let tag = self.start(command).await;
        self.finish(&tag).await
    }

    pub async fn ok(&mut self, command: &str) -> ImapAnswer {
        let answer = self.command(command).await;
        assert!(answer.is_ok(), "{command}: {answer:?}");
        answer
    }

    pub async fn refused(&mut self, command: &str, status: &str) -> ImapAnswer {
        let answer = self.command(command).await;
        assert!(answer.status.starts_with(status), "{command}: {answer:?}");
        answer
    }

    pub async fn append(&mut self, folder: &str, arguments: &str, message: &str) -> ImapAnswer {
        let command = format!("APPEND \"{folder}\" {arguments}{{{}+}}\r\n{message}", message.len());
        self.command(&command).await
    }

    pub async fn expect_close(&mut self) {
        let closing = async { while self.read_more().await {} };
        timeout(PATIENCE, closing).await.expect("the server closes the connection");
    }
}

fn literal_size(line: &[u8]) -> Option<usize> {
    let line = line.strip_suffix(b"}")?;
    let start = line.iter().rposition(|byte| *byte == b'{')?;
    std::str::from_utf8(&line[start + 1..]).ok()?.parse().ok()
}
