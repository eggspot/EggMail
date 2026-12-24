use std::fs::{File, OpenOptions};
use std::io::{self, BufWriter, Write as _};
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use eggmail_smtp_protocol::Reply;
use tokio::time::Instant;

const BETWEEN_FLUSHES: Duration = Duration::from_secs(1);

pub(crate) struct Acknowledgements(Option<Mutex<AckLog>>);

struct AckLog {
    file: BufWriter<File>,
    flushed_at: Instant,
}

impl Acknowledgements {
    pub(crate) fn open(path: Option<&Path>) -> io::Result<Self> {
        let open = |path| {
            let file = OpenOptions::new().create(true).append(true).open(path)?;
            io::Result::Ok(Mutex::new(AckLog { file: BufWriter::new(file), flushed_at: Instant::now() }))
        };
        Ok(Self(path.map(open).transpose()?))
    }

    pub(crate) fn record(&self, sequence: u64, bytes: usize, reply: &Reply) -> io::Result<()> {
        let Some(log) = &self.0 else {
            return Ok(());
        };
        let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
        writeln!(log.file, "{sequence}\t{bytes}\t{reply}")?;
        if log.flushed_at.elapsed() >= BETWEEN_FLUSHES {
            log.flushed_at = Instant::now();
            log.file.flush()?;
        }

        Ok(())
    }

    pub(crate) fn flush(&self) -> io::Result<()> {
        match &self.0 {
            Some(log) => log.lock().unwrap_or_else(PoisonError::into_inner).file.flush(),
            None => Ok(()),
        }
    }
}
