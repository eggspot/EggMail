use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use time::OffsetDateTime;
use uuid::Uuid;

use crate::clock::{Clock, SystemClock};

pub const SOURCE_NAME: &str = "Mta.Message";
pub const SUBMIT_SPAN: &str = "mta.submit";
pub const QUEUE_WAIT_SPAN: &str = "mta.queue.wait";
pub const DELIVERY_ATTEMPT_SPAN: &str = "mta.delivery.attempt";
pub const WEBHOOK_DELIVER_SPAN: &str = "mta.webhook.deliver";
pub const MESSAGE_ID_TAG: &str = "mta.message.id";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpanKind {
    #[default]
    Internal,
    Server,
    Client,
    Producer,
    Consumer,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TagValue {
    Text(String),
    Integer(i64),
    Boolean(bool),
}

impl From<&str> for TagValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<String> for TagValue {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<i64> for TagValue {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}

impl From<bool> for TagValue {
    fn from(value: bool) -> Self {
        Self::Boolean(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SpanStatus {
    #[default]
    Unset,
    Ok,
    Error(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TraceContext {
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
}

#[derive(Debug, Clone, PartialEq)]
pub struct FinishedSpan {
    pub name: &'static str,
    pub kind: SpanKind,
    pub trace_id: [u8; 16],
    pub span_id: [u8; 8],
    pub parent_span_id: Option<[u8; 8]>,
    pub started: OffsetDateTime,
    pub ended: OffsetDateTime,
    pub tags: Vec<(&'static str, TagValue)>,
    pub status: SpanStatus,
}

pub trait SpanSink: Send + Sync {
    fn finished(&self, span: FinishedSpan);
}

#[derive(Clone)]
pub struct MessageTracer {
    shared: Option<Arc<Shared>>,
}

struct Shared {
    sink: Box<dyn SpanSink>,
    clock: Arc<dyn Clock>,
    sample_ratio: f64,
    unattached_spans: AtomicU64,
}

impl Default for MessageTracer {
    fn default() -> Self {
        Self::disabled()
    }
}

impl MessageTracer {
    pub fn disabled() -> Self {
        Self { shared: None }
    }

    pub fn new(sink: Box<dyn SpanSink>, sample_ratio: f64) -> Self {
        Self::with_clock(sink, sample_ratio, Arc::new(SystemClock))
    }

    pub fn with_clock(sink: Box<dyn SpanSink>, sample_ratio: f64, clock: Arc<dyn Clock>) -> Self {
        let sample_ratio = if sample_ratio.is_nan() { 0.0 } else { sample_ratio.clamp(0.0, 1.0) };
        Self { shared: Some(Arc::new(Shared { sink, clock, sample_ratio, unattached_spans: AtomicU64::new(0) })) }
    }

    pub fn is_enabled(&self) -> bool {
        self.shared.is_some()
    }

    pub fn sample_ratio(&self) -> f64 {
        self.shared.as_ref().map_or(0.0, |shared| shared.sample_ratio)
    }

    pub fn start(&self, name: &'static str, message_id: Uuid, kind: SpanKind) -> Option<Span> {
        self.start_at(name, message_id, kind, None)
    }

    pub fn start_at(
        &self,
        name: &'static str,
        message_id: Uuid,
        kind: SpanKind,
        started: Option<OffsetDateTime>,
    ) -> Option<Span> {
        let shared = self.shared.as_ref()?;
        if message_id.is_nil() || !is_sampled(message_id, shared.sample_ratio) {
            return None;
        }

        let root = root_context_of(message_id);
        let mut span = Span::new(shared, name, kind, root.trace_id, Some(root.span_id), started);
        span.set_tag(MESSAGE_ID_TAG, message_id.simple().to_string());
        Some(span)
    }

    pub fn start_unattached(&self, name: &'static str, kind: SpanKind) -> Option<Span> {
        let shared = self.shared.as_ref()?;
        let earlier = shared.unattached_spans.fetch_add(1, Ordering::Relaxed) as f64;
        let ratio = shared.sample_ratio;
        if ((earlier + 1.0) * ratio).floor() <= (earlier * ratio).floor() {
            return None;
        }

        Some(Span::new(shared, name, kind, Uuid::new_v4().into_bytes(), None, None))
    }
}

pub fn is_sampled(message_id: Uuid, sample_ratio: f64) -> bool {
    const RANDOM_BITS: u64 = 0x3FFF_FFFF_FFFF_FFFF;
    if sample_ratio >= 1.0 {
        return true;
    }

    let random = message_id.as_u64_pair().1 & RANDOM_BITS;
    random < (sample_ratio * (RANDOM_BITS as f64)) as u64
}

pub fn root_context_of(message_id: Uuid) -> TraceContext {
    let trace_id = message_id.into_bytes();
    let mut span_id: [u8; 8] = std::array::from_fn(|i| trace_id[i] ^ trace_id[i + 8] ^ 0x5A);
    span_id[7] |= 1;
    TraceContext { trace_id, span_id }
}

pub struct Span {
    shared: Arc<Shared>,
    record: Option<FinishedSpan>,
}

impl Span {
    fn new(
        shared: &Arc<Shared>,
        name: &'static str,
        kind: SpanKind,
        trace_id: [u8; 16],
        parent_span_id: Option<[u8; 8]>,
        started: Option<OffsetDateTime>,
    ) -> Self {
        let started = started.unwrap_or_else(|| shared.clock.now());
        let record = FinishedSpan {
            name,
            kind,
            trace_id,
            span_id: (Uuid::new_v4().as_u64_pair().1).to_be_bytes(),
            parent_span_id,
            started,
            ended: started,
            tags: Vec::new(),
            status: SpanStatus::Unset,
        };
        Self { shared: Arc::clone(shared), record: Some(record) }
    }

    pub fn set_tag(&mut self, name: &'static str, value: impl Into<TagValue>) {
        if let Some(record) = &mut self.record {
            record.tags.retain(|(existing, _)| *existing != name);
            record.tags.push((name, value.into()));
        }
    }

    pub fn set_status(&mut self, status: SpanStatus) {
        if let Some(record) = &mut self.record {
            record.status = status;
        }
    }

    pub fn trace_id(&self) -> [u8; 16] {
        self.record.as_ref().map_or([0; 16], |record| record.trace_id)
    }

    pub fn span_id(&self) -> [u8; 8] {
        self.record.as_ref().map_or([0; 8], |record| record.span_id)
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        if let Some(mut record) = self.record.take() {
            record.ended = self.shared.clock.now().max(record.started);
            self.shared.sink.finished(record);
        }
    }
}
