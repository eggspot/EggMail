use std::error::Error;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use bytes::Bytes;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::time::{Instant, Sleep, sleep};

const LARGEST_WRITE: usize = 256 * 1024;

struct PauseTimer {
    longest: Duration,
    end: Pin<Box<Sleep>>,
    is_running: bool,
}

impl PauseTimer {
    fn new(longest: Duration) -> Self {
        Self { longest, end: Box::pin(sleep(longest)), is_running: false }
    }

    fn unless_too_long<T>(&mut self, progress: Poll<io::Result<T>>, cx: &mut Context<'_>) -> Poll<io::Result<T>> {
        if progress.is_ready() {
            self.is_running = false;
            return progress;
        }

        if !self.is_running {
            self.is_running = true;
            self.end.as_mut().reset(Instant::now() + self.longest);
        }

        ready!(self.end.as_mut().poll(cx));
        Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "the client paused for too long")))
    }
}

pub struct WatchedStream<S> {
    stream: S,
    reads: Option<PauseTimer>,
    writes: PauseTimer,
}

impl<S> WatchedStream<S> {
    pub fn new(stream: S, longest_read_pause: Option<Duration>, longest_write_pause: Duration) -> Self {
        Self { stream, reads: longest_read_pause.map(PauseTimer::new), writes: PauseTimer::new(longest_write_pause) }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for WatchedStream<S> {
    fn poll_read(self: Pin<&mut Self>, cx: &mut Context<'_>, buffer: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let progress = Pin::new(&mut this.stream).poll_read(cx, buffer);
        match &mut this.reads {
            Some(reads) => reads.unless_too_long(progress, cx),
            None => progress,
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for WatchedStream<S> {
    fn poll_write(self: Pin<&mut Self>, cx: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        let progress = Pin::new(&mut this.stream).poll_write(cx, &bytes[..bytes.len().min(LARGEST_WRITE)]);
        this.writes.unless_too_long(progress, cx)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        parts: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        if let Some(large) = parts.iter().find(|part| !part.is_empty()).filter(|part| part.len() > LARGEST_WRITE) {
            return self.poll_write(cx, large);
        }

        let fitting = parts.iter().scan(0, |written, part| {
            *written += part.len();
            Some(*written)
        });
        let fitting = fitting.take_while(|written| *written <= LARGEST_WRITE).count();
        let this = self.get_mut();
        let progress = Pin::new(&mut this.stream).poll_write_vectored(cx, &parts[..fitting]);
        this.writes.unless_too_long(progress, cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.stream.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let progress = Pin::new(&mut this.stream).poll_flush(cx);
        this.writes.unless_too_long(progress, cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let progress = Pin::new(&mut this.stream).poll_shutdown(cx);
        this.writes.unless_too_long(progress, cx)
    }
}

pub struct Upload {
    body: Incoming,
    pauses: PauseTimer,
}

impl Upload {
    pub fn new(body: Incoming, longest_pause: Duration) -> Self {
        Self { body, pauses: PauseTimer::new(longest_pause) }
    }
}

impl Body for Upload {
    type Data = Bytes;
    type Error = Box<dyn Error + Send + Sync>;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        let this = self.get_mut();
        let progress = Pin::new(&mut this.body).poll_frame(cx).map(Ok);
        match ready!(this.pauses.unless_too_long(progress, cx)) {
            Ok(frame) => Poll::Ready(frame.map(|frame| frame.map_err(Into::into))),
            Err(too_long) => Poll::Ready(Some(Err(too_long.into()))),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}
