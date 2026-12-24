use std::error::Error;
use std::fmt;
use std::io;
use std::net::IpAddr;

use eggmail_smtp_protocol::Reply;
use eggmail_tls::PeerReport;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Connect,
    Greeting,
    Hello,
    StartTls,
    Authentication,
    Sender,
    Recipient,
    Data,
    EndOfData,
    Idle,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Connect => "connect",
            Self::Greeting => "the greeting",
            Self::Hello => "EHLO",
            Self::StartTls => "STARTTLS",
            Self::Authentication => "AUTH",
            Self::Sender => "MAIL FROM",
            Self::Recipient => "RCPT TO",
            Self::Data => "DATA",
            Self::EndOfData => "the end of data",
            Self::Idle => "a check between messages",
        })
    }
}

#[derive(Debug)]
pub enum ClientErrorKind {
    TimedOut,
    ClosedByServer,
    Broken(io::Error),
    InvalidReply,
    Refused(Reply),
    StartTlsNotOffered,
    StartTlsRefused(Reply),
    DataBeforeHandshake,
    HandshakeFailed { source: io::Error, peer: Option<Box<PeerReport>> },
    CredentialsNeedTls,
}

#[derive(Debug)]
pub struct ClientError {
    pub stage: Stage,
    pub kind: ClientErrorKind,
    pub local_address: Option<IpAddr>,
}

impl ClientError {
    pub(crate) fn new(stage: Stage, kind: ClientErrorKind) -> Self {
        Self { stage, kind, local_address: None }
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let stage = self.stage;
        match &self.kind {
            ClientErrorKind::TimedOut => write!(f, "timeout at {stage}"),
            ClientErrorKind::ClosedByServer => write!(f, "the server closed the connection at {stage}"),
            ClientErrorKind::Broken(error) => write!(f, "connection lost at {stage}: {error}"),
            ClientErrorKind::InvalidReply => write!(f, "invalid reply at {stage}"),
            ClientErrorKind::Refused(reply) => write!(f, "{stage} refused: {reply}"),
            ClientErrorKind::StartTlsNotOffered => f.write_str("TLS is required but STARTTLS is not offered"),
            ClientErrorKind::StartTlsRefused(reply) => {
                write!(f, "TLS is required but STARTTLS is refused: {reply}")
            }
            ClientErrorKind::DataBeforeHandshake => {
                f.write_str("the server sent data between STARTTLS and the handshake (possible injection)")
            }
            ClientErrorKind::HandshakeFailed { source, .. } => write!(f, "TLS handshake failed: {source}"),
            ClientErrorKind::CredentialsNeedTls => f.write_str("credentials are not sent without TLS"),
        }
    }
}

impl Error for ClientError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &self.kind {
            ClientErrorKind::Broken(error) | ClientErrorKind::HandshakeFailed { source: error, .. } => Some(error),
            _ => None,
        }
    }
}
