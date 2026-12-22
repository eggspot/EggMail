use std::error::Error;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::message_trace::{FinishedSpan, SpanSink, TagValue};
use eggmail_core::{LogLevel, MessageTracer, MtaLog};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub level: LogLevel,
    pub source: String,
    pub message: String,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct RecordedLog {
    entries: Mutex<Vec<LogEntry>>,
}

impl RecordedLog {
    pub fn entries(&self) -> Vec<LogEntry> {
        lock(&self.entries).clone()
    }

    pub fn at(&self, level: LogLevel) -> Vec<LogEntry> {
        self.entries().into_iter().filter(|entry| entry.level == level).collect()
    }
}

impl MtaLog for RecordedLog {
    fn is_enabled(&self, _level: LogLevel) -> bool {
        true
    }

    fn write(&self, level: LogLevel, source: &str, message: &str, error: Option<&(dyn Error + 'static)>) {
        let entry = LogEntry {
            level,
            source: source.to_owned(),
            message: message.to_owned(),
            error: error.map(ToString::to_string),
        };
        lock(&self.entries).push(entry);
    }
}

#[derive(Clone, Default)]
pub struct RecordedSpans {
    spans: Arc<Mutex<Vec<FinishedSpan>>>,
}

impl RecordedSpans {
    pub fn tracer(&self) -> MessageTracer {
        MessageTracer::new(Box::new(self.clone()), 1.0)
    }

    pub fn all(&self) -> Vec<FinishedSpan> {
        lock(&self.spans).clone()
    }
}

impl SpanSink for RecordedSpans {
    fn finished(&self, span: FinishedSpan) {
        lock(&self.spans).push(span);
    }
}

pub fn tag_of<'a>(span: &'a FinishedSpan, name: &str) -> Option<&'a TagValue> {
    span.tags.iter().find(|(known, _)| *known == name).map(|(_, value)| value)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
