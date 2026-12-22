use std::sync::Arc;

use bytes::Bytes;
use http::{HeaderMap, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Incoming;

use crate::connection::Connection;
use crate::error::HttpError;
use crate::pool::Pool;
use crate::target::Target;

pub struct HttpResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: ResponseBody,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }
}

pub struct ResponseBody {
    incoming: Incoming,
    lease: Option<Lease>,
}

pub(crate) struct Lease {
    pub(crate) connection: Connection,
    pub(crate) target: Target,
    pub(crate) pool: Arc<Pool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    pub bytes: Vec<u8>,
    pub is_complete: bool,
}

impl ResponseBody {
    pub(crate) fn new(incoming: Incoming, lease: Lease) -> Self {
        Self { incoming, lease: Some(lease) }
    }

    pub async fn next_chunk(&mut self) -> Result<Option<Bytes>, HttpError> {
        loop {
            match self.incoming.frame().await {
                Some(Ok(frame)) => {
                    if let Ok(data) = frame.into_data() {
                        return Ok(Some(data));
                    }
                }
                Some(Err(error)) => {
                    self.lease = None;
                    return Err(HttpError::Broken(error));
                }
                None => {
                    if let Some(Lease { connection, target, pool }) = self.lease.take() {
                        pool.keep(target, connection);
                    }

                    return Ok(None);
                }
            }
        }
    }

    pub async fn read(mut self, max_bytes: usize) -> Result<Content, HttpError> {
        let mut bytes = Vec::new();
        while let Some(chunk) = self.next_chunk().await? {
            let room = max_bytes - bytes.len();
            if chunk.len() > room {
                bytes.extend_from_slice(&chunk[..room]);
                return Ok(Content { bytes, is_complete: false });
            }

            bytes.extend_from_slice(&chunk);
        }

        Ok(Content { bytes, is_complete: true })
    }
}
