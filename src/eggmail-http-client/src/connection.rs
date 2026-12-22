use bytes::Bytes;
use http::{Request, Response};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::client::conn::http1::{self, SendRequest};
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::error::HttpError;

const MAX_RESPONSE_HEAD_BYTES: usize = 16 * 1024;

pub(crate) type Message = Request<Full<Bytes>>;

pub(crate) enum SendFailure {
    NotSent(Box<Message>),
    Failed(HttpError),
}

pub(crate) struct Connection {
    sender: SendRequest<Full<Bytes>>,
    driver: AbortHandle,
    opened_at: Instant,
}

impl Connection {
    pub(crate) async fn start<S>(stream: S) -> Result<Self, HttpError>
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut builder = http1::Builder::new();
        builder.max_header_size(MAX_RESPONSE_HEAD_BYTES);
        let (sender, driver) = builder.handshake(TokioIo::new(stream)).await.map_err(HttpError::Broken)?;
        let driver = tokio::spawn(async move { drop(driver.await) }).abort_handle();
        Ok(Self { sender, driver, opened_at: Instant::now() })
    }

    pub(crate) fn opened_at(&self) -> Instant {
        self.opened_at
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.sender.is_closed()
    }

    pub(crate) async fn send(&mut self, message: Message) -> Result<Response<Incoming>, SendFailure> {
        if self.sender.ready().await.is_err() {
            return Err(SendFailure::NotSent(Box::new(message)));
        }

        self.sender.try_send_request(message).await.map_err(|mut failure| match failure.take_message() {
            Some(message) => SendFailure::NotSent(Box::new(message)),
            None => SendFailure::Failed(HttpError::Broken(failure.into_error())),
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.driver.abort();
    }
}
