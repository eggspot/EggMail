use aws_lc_rs::digest::{Context, Digest, SHA256};

use crate::canonicalization::{CanonicalSink, Canonicalization};

const BUFFER_LENGTH: usize = 1024;

pub struct Sha256Sink {
    context: Context,
    buffer: [u8; BUFFER_LENGTH],
    buffered: usize,
    remaining: u64,
    received: u64,
}

#[derive(Debug, Clone, Copy)]
pub struct BodyHash {
    pub digest: Digest,
    pub canonical_length: u64,
}

impl BodyHash {
    pub fn of(body: &[u8], canonicalization: Canonicalization, limit: Option<u64>) -> Self {
        let mut sink = Sha256Sink::limited_to(limit.unwrap_or(u64::MAX));
        canonicalization.write_body(body, &mut sink);
        let canonical_length = sink.received;
        Self { digest: sink.finish(), canonical_length }
    }
}

impl Default for Sha256Sink {
    fn default() -> Self {
        Self::limited_to(u64::MAX)
    }
}

impl Sha256Sink {
    pub fn limited_to(limit: u64) -> Self {
        Self {
            context: Context::new(&SHA256),
            buffer: [0; BUFFER_LENGTH],
            buffered: 0,
            remaining: limit,
            received: 0,
        }
    }

    pub fn finish(mut self) -> Digest {
        self.flush();
        self.context.finish()
    }

    fn flush(&mut self) {
        self.context.update(&self.buffer[..self.buffered]);
        self.buffered = 0;
    }
}

impl CanonicalSink for Sha256Sink {
    fn write(&mut self, bytes: &[u8]) {
        self.received += bytes.len() as u64;
        let kept = usize::try_from(self.remaining).unwrap_or(usize::MAX).min(bytes.len());
        let bytes = &bytes[..kept];
        self.remaining -= kept as u64;
        if bytes.len() > BUFFER_LENGTH - self.buffered {
            self.flush();
        }

        if bytes.len() > BUFFER_LENGTH {
            self.context.update(bytes);
        } else {
            self.buffer[self.buffered..self.buffered + bytes.len()].copy_from_slice(bytes);
            self.buffered += bytes.len();
        }
    }
}
