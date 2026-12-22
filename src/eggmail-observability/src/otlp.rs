mod export_queue;
mod messages;
mod options;
mod shipper;
mod transport;

use std::error::Error;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::message_trace::{FinishedSpan, SpanSink};
use eggmail_core::{Clock, LogLevel, MtaLog, ids};
use rustls::RootCertStore;
use time::OffsetDateTime;
use tokio::sync::watch;
use tokio::task::JoinSet;

pub use options::{OtlpOptions, OtlpTransport, parse_pairs};
pub use transport::OtlpSetupError;

use crate::console_log::with_causes;
use crate::metric_catalog::MetricCatalog;
use export_queue::ExportQueue;
use messages::{Export, LogRecord, Origin};
use shipper::Shipper;
use transport::Transport;

pub struct OtlpExporter {
    options: OtlpOptions,
    transport: Transport,
    origin: Arc<Origin>,
    clock: Arc<dyn Clock>,
    problems: Arc<dyn MtaLog>,
    started: OffsetDateTime,
    spans: Arc<ExportQueue<FinishedSpan>>,
    logs: Arc<ExportQueue<LogRecord>>,
    stop: watch::Sender<bool>,
    exports: Mutex<JoinSet<()>>,
}

impl OtlpExporter {
    pub fn start(
        options: OtlpOptions,
        roots: &RootCertStore,
        clock: Arc<dyn Clock>,
        problems: Arc<dyn MtaLog>,
    ) -> Result<Self, OtlpSetupError> {
        let exporter = Self {
            transport: Transport::new(&options, roots)?,
            origin: Arc::new(Origin::new(&options, ids::new_id())),
            started: clock.now(),
            clock,
            problems,
            spans: Arc::new(ExportQueue::new("traces")),
            logs: Arc::new(ExportQueue::new("logs")),
            stop: watch::Sender::new(false),
            exports: Mutex::default(),
            options,
        };
        exporter.export_queue(&exporter.spans, Origin::traces);
        exporter.export_queue(&exporter.logs, Origin::logs);
        Ok(exporter)
    }

    pub fn span_sink(&self) -> Box<dyn SpanSink> {
        Box::new(QueuedSpans(Arc::clone(&self.spans)))
    }

    pub fn log(&self, minimum: LogLevel) -> Arc<dyn MtaLog> {
        Arc::new(QueuedLog { minimum, clock: Arc::clone(&self.clock), logs: Arc::clone(&self.logs) })
    }

    pub fn export_metrics(&self, catalog: Arc<MetricCatalog>) {
        let shipper = self.shipper("metrics");
        let origin = Arc::clone(&self.origin);
        let clock = Arc::clone(&self.clock);
        let (started, interval) = (self.started, self.options.metrics_interval);
        let mut stop = self.stop.subscribe();
        self.run(async move {
            let mut is_stopping = false;
            while !is_stopping {
                is_stopping = was_stopped_within(&mut stop, interval).await;
                shipper.ship(origin.metrics(&catalog.read(), started, clock.now()), &mut stop).await;
            }
        });
    }

    pub async fn stop(&self) {
        self.stop.send_replace(true);
        let exports = std::mem::take(&mut *self.exports.lock().unwrap_or_else(PoisonError::into_inner));
        let _ = tokio::time::timeout(self.options.stop_timeout, exports.join_all()).await;
    }

    fn export_queue<T: Send + 'static>(
        &self,
        queue: &Arc<ExportQueue<T>>,
        export_of: fn(&Origin, Vec<T>) -> Export,
    ) {
        let shipper = self.shipper(queue.signal());
        let origin = Arc::clone(&self.origin);
        let queue = Arc::clone(queue);
        let interval = self.options.batch_interval;
        let mut stop = self.stop.subscribe();
        self.run(async move {
            let mut is_stopping = false;
            while !is_stopping {
                is_stopping = tokio::select! {
                    was_stopped = was_stopped_within(&mut stop, interval) => was_stopped,
                    () = queue.has_full_batch() => false,
                };
                while let Some(batch) = queue.take_batch() {
                    shipper.ship(export_of(&origin, batch), &mut stop).await;
                }
            }
        });
    }

    fn shipper(&self, signal: &'static str) -> Shipper {
        Shipper::new(signal, self.transport.clone(), Arc::clone(&self.problems))
    }

    fn run(&self, export: impl Future<Output = ()> + Send + 'static) {
        self.exports.lock().unwrap_or_else(PoisonError::into_inner).spawn(export);
    }
}

async fn was_stopped_within(stop: &mut watch::Receiver<bool>, wait: Duration) -> bool {
    tokio::time::timeout(wait, stop.wait_for(|is_stopped| *is_stopped)).await.is_ok()
}

struct QueuedSpans(Arc<ExportQueue<FinishedSpan>>);

impl SpanSink for QueuedSpans {
    fn finished(&self, span: FinishedSpan) {
        self.0.add(span);
    }
}

struct QueuedLog {
    minimum: LogLevel,
    clock: Arc<dyn Clock>,
    logs: Arc<ExportQueue<LogRecord>>,
}

impl MtaLog for QueuedLog {
    fn is_enabled(&self, level: LogLevel) -> bool {
        level >= self.minimum
    }

    fn write(&self, level: LogLevel, source: &str, message: &str, error: Option<&(dyn Error + 'static)>) {
        if self.is_enabled(level) {
            self.logs.add(LogRecord {
                at: self.clock.now(),
                level,
                source: source.to_owned(),
                message: message.to_owned(),
                error: error.map(with_causes),
            });
        }
    }
}
