use std::future::{self, Future};
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};

pub struct ScriptedServer {
    pub address: SocketAddr,
    accept_loop: JoinHandle<()>,
}

impl ScriptedServer {
    pub async fn start<F, W>(script: F) -> Self
    where
        F: Fn(ScriptedPeer) -> W + Send + Sync + 'static,
        W: Future<Output = io::Result<()>> + Send + 'static,
    {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a free port");
        let address = listener.local_addr().expect("a bound address");
        let script = Arc::new(script);
        let accept_loop = tokio::spawn(async move {
            let mut conversations = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let script = Arc::clone(&script);
                conversations.spawn(async move { script(ScriptedPeer { stream, unread: Vec::new() }).await });
            }
        });
        Self { address, accept_loop }
    }
}

impl Drop for ScriptedServer {
    fn drop(&mut self) {
        self.accept_loop.abort();
    }
}

pub struct ScriptedPeer {
    stream: TcpStream,
    unread: Vec<u8>,
}

impl ScriptedPeer {
    pub async fn send(&mut self, text: &str) -> io::Result<()> {
        self.stream.write_all(text.as_bytes()).await
    }

    pub async fn read_line(&mut self) -> io::Result<String> {
        loop {
            if let Some(end) = self.unread.iter().position(|byte| *byte == b'\n') {
                let line: Vec<u8> = self.unread.drain(..=end).collect();
                return Ok(String::from_utf8_lossy(&line).trim_end().to_owned());
            }

            self.read_more().await?;
        }
    }

    pub async fn read_data(&mut self) -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        loop {
            let line = self.read_line().await?;
            if line == "." {
                return Ok(lines);
            }

            lines.push(line);
        }
    }

    pub async fn read_bytes(&mut self, count: usize) -> io::Result<Vec<u8>> {
        while self.unread.len() < count {
            self.read_more().await?;
        }

        Ok(self.unread.drain(..count).collect())
    }

    pub async fn answer(&mut self, reply: &str) -> io::Result<String> {
        let line = self.read_line().await?;
        self.send(reply).await?;
        Ok(line)
    }

    pub async fn stay_silent(&mut self) -> io::Result<()> {
        future::pending().await
    }

    pub async fn wait_for_close(&mut self) -> io::Result<()> {
        loop {
            self.read_more().await?;
        }
    }

    async fn read_more(&mut self) -> io::Result<()> {
        match self.stream.read_buf(&mut self.unread).await? {
            0 => Err(io::ErrorKind::UnexpectedEof.into()),
            _ => Ok(()),
        }
    }
}
