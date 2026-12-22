use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eggmail_core::{LogLevel, MtaLog};
use tokio::sync::watch;

use super::messages::Export;
use super::transport::{ExportError, Transport};
use super::was_stopped_within;
use crate::metrics;

const LOG_SOURCE: &str = "telemetry";
const RETRY_DELAYS: [Duration; 4] =
    [Duration::from_secs(1), Duration::from_secs(2), Duration::from_secs(4), Duration::from_secs(8)];
const MAX_RETRY_DELAY: Duration = Duration::from_secs(30);

pub(crate) struct Shipper {
    signal: &'static str,
    transport: Transport,
    problems: Arc<dyn MtaLog>,
    is_failing: AtomicBool,
}

impl Shipper {
    pub(crate) fn new(signal: &'static str, transport: Transport, problems: Arc<dyn MtaLog>) -> Self {
        Self { signal, transport, problems, is_failing: AtomicBool::new(false) }
    }

    pub(crate) async fn ship(&self, export: Export, stop: &mut watch::Receiver<bool>) {
        let mut delays = RETRY_DELAYS.iter();
        loop {
            let error = match self.transport.send(export.clone()).await {
                Ok(()) => return self.note_success(),
                Err(error) => error,
            };
            self.note_failure(&error);
            let Some(delay) = delays.next().filter(|_| error.is_temporary && !*stop.borrow()) else {
                return;
            };
            let wait = error.retry_after.unwrap_or(*delay).min(MAX_RETRY_DELAY);
            was_stopped_within(stop, wait).await;
        }
    }

    fn note_success(&self) {
        if self.is_failing.swap(false, Ordering::Relaxed) {
            let message = format!("the OTLP collector takes {} again", self.signal);
            self.problems.write(LogLevel::Information, LOG_SOURCE, &message, None);
        }
    }

    fn note_failure(&self, error: &ExportError) {
        metrics::EXPORT_FAILURES.add_for(&[self.signal], 1);
        if !self.is_failing.swap(true, Ordering::Relaxed) {
            let message = format!("the OTLP collector did not take {}; said once until it does", self.signal);
            self.problems.write(LogLevel::Warning, LOG_SOURCE, &message, Some(error));
        }
    }
}
