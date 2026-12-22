use std::io;
use std::mem;
use std::sync::Arc;

use bytes::BytesMut;
use rustls::ClientConfig;
use rustls::pki_types::ServerName;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::{TlsAcceptor, TlsConnector, TlsStream};

use crate::negotiated::NegotiatedTls;

#[derive(Debug)]
pub enum Transport {
    Plain(TcpStream),
    Encrypted(Box<TlsStream<TcpStream>>),
    Closed,
}

impl Transport {
    pub async fn read(&mut self, buffer: &mut BytesMut) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read_buf(buffer).await,
            Self::Encrypted(stream) => stream.read_buf(buffer).await,
            Self::Closed => Ok(0),
        }
    }

    pub async fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.write_all(bytes).await,
            Self::Encrypted(stream) => {
                stream.write_all(bytes).await?;
                stream.flush().await
            }
            Self::Closed => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    pub async fn shut_down(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.shutdown().await,
            Self::Encrypted(stream) => stream.shutdown().await,
            Self::Closed => Ok(()),
        }
    }

    pub async fn accept_tls(&mut self, acceptor: &TlsAcceptor) -> io::Result<NegotiatedTls> {
        let stream = self.take_plain()?;
        let stream = acceptor.accept(stream).await?;
        self.continue_encrypted(stream.into())
    }

    pub async fn start_tls(&mut self, config: Arc<ClientConfig>, server_name: &str) -> io::Result<NegotiatedTls> {
        let stream = self.take_plain()?;
        let server_name = ServerName::try_from(server_name.to_owned())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
        let stream = TlsConnector::from(config).connect(server_name, stream).await?;
        self.continue_encrypted(stream.into())
    }

    fn take_plain(&mut self) -> io::Result<TcpStream> {
        match mem::replace(self, Self::Closed) {
            Self::Plain(stream) => Ok(stream),
            Self::Encrypted(_) | Self::Closed => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    fn continue_encrypted(&mut self, stream: TlsStream<TcpStream>) -> io::Result<NegotiatedTls> {
        let negotiated = NegotiatedTls::of(stream.get_ref().1).ok_or(io::ErrorKind::InvalidData)?;
        *self = Self::Encrypted(Box::new(stream));
        Ok(negotiated)
    }
}
