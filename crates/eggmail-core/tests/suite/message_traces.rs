use std::sync::{Arc, Mutex};
use std::time::Duration;

use eggmail_core::message_trace::{
    DELIVERY_ATTEMPT_SPAN, FinishedSpan, MESSAGE_ID_TAG, QUEUE_WAIT_SPAN, SUBMIT_SPAN, SpanKind, SpanSink, TagValue,
    WEBHOOK_DELIVER_SPAN, is_sampled, root_context_of,
};
use eggmail_core::{MessageTracer, ids};
use eggmail_testkit::ManualClock;
use time::macros::datetime;
use uuid::Uuid;

#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<Vec<FinishedSpan>>>);

impl Recorder {
    fn spans(&self) -> Vec<FinishedSpan> {
        self.0.lock().expect("no test panicked while recording").clone()
    }
}

impl SpanSink for Recorder {
    fn finished(&self, span: FinishedSpan) {
        self.0.lock().expect("no test panicked while recording").push(span);
    }
}

fn recording_tracer(sample_ratio: f64) -> (MessageTracer, Recorder) {
    let recorder = Recorder::default();
    (MessageTracer::new(Box::new(recorder.clone()), sample_ratio), recorder)
}

#[test]
fn a_disabled_tracer_starts_no_span() {
    let tracer = MessageTracer::disabled();
    assert!(!tracer.is_enabled());
    assert!(tracer.start(SUBMIT_SPAN, ids::new_id(), SpanKind::Internal).is_none());
    assert!(tracer.start_unattached(WEBHOOK_DELIVER_SPAN, SpanKind::Client).is_none());
}

#[test]
fn the_trace_id_is_the_message_id_and_every_span_of_a_message_shares_one_parent() {
    let (tracer, recorder) = recording_tracer(1.0);
    let message = ids::new_id();
    drop(tracer.start(SUBMIT_SPAN, message, SpanKind::Internal));
    drop(tracer.start(DELIVERY_ATTEMPT_SPAN, message, SpanKind::Client));

    let spans = recorder.spans();
    let [submit, attempt] = spans.as_slice() else {
        panic!("two spans were started, {} were recorded", spans.len());
    };
    assert_eq!(submit.trace_id, message.into_bytes());
    assert_eq!(attempt.trace_id, submit.trace_id);
    assert_eq!(attempt.kind, SpanKind::Client);
    assert_eq!(submit.parent_span_id, Some(root_context_of(message).span_id));
    assert_eq!(attempt.parent_span_id, submit.parent_span_id);
    assert_ne!(submit.span_id, attempt.span_id);
    assert_eq!(submit.tags, [(MESSAGE_ID_TAG, TagValue::Text(ids::compact(message)))]);
}

#[test]
fn the_root_context_depends_only_on_the_message_id() {
    let message = ids::new_id();
    assert_eq!(root_context_of(message), root_context_of(message));
    assert_ne!(root_context_of(message).trace_id, root_context_of(ids::new_id()).trace_id);
    assert_ne!(root_context_of(Uuid::nil()).span_id, [0; 8]);
}

#[test]
fn a_queue_wait_span_can_start_in_the_past() {
    let accepted = datetime!(2026-10-12 08:00 UTC);
    let clock = Arc::new(ManualClock::starting_at(accepted));
    clock.advance(Duration::from_secs(180));
    let recorder = Recorder::default();
    let tracer = MessageTracer::with_clock(Box::new(recorder.clone()), 1.0, clock);
    drop(tracer.start_at(QUEUE_WAIT_SPAN, ids::new_id(), SpanKind::Internal, Some(accepted)));

    let span = recorder.spans().remove(0);
    assert_eq!(span.started, accepted);
    assert_eq!(span.ended - span.started, Duration::from_secs(180));
}

#[test]
fn an_empty_message_id_starts_no_span() {
    let (tracer, recorder) = recording_tracer(1.0);
    assert!(tracer.start(SUBMIT_SPAN, Uuid::nil(), SpanKind::Internal).is_none());
    assert!(recorder.spans().is_empty());
}

#[test]
fn setting_a_tag_again_replaces_its_value() {
    let (tracer, recorder) = recording_tracer(1.0);
    let mut span = tracer.start(SUBMIT_SPAN, ids::new_id(), SpanKind::Internal).expect("a sampled span");
    span.set_tag("attempt", 1_i64);
    span.set_tag("attempt", 2_i64);
    drop(span);
    let recorded = recorder.spans().remove(0);
    let attempts: Vec<_> = recorded.tags.into_iter().filter(|(name, _)| *name == "attempt").collect();
    assert_eq!(attempts, [("attempt", TagValue::Integer(2))]);
}

#[test]
fn the_sample_decision_comes_from_the_message_id_and_follows_the_ratio() {
    let messages: Vec<Uuid> = (0..20_000).map(|_| ids::new_id()).collect();
    assert!(messages.iter().all(|id| is_sampled(*id, 1.0)));
    assert!(!messages.iter().any(|id| is_sampled(*id, 0.0)));
    let sampled = || messages.iter().filter(|id| is_sampled(**id, 0.1)).count();
    assert!((1700..=2300).contains(&sampled()), "{}", sampled());
    assert_eq!(sampled(), sampled());
}

#[test]
fn a_ratio_out_of_range_is_clamped() {
    assert_eq!(recording_tracer(7.0).0.sample_ratio(), 1.0);
    assert_eq!(recording_tracer(-1.0).0.sample_ratio(), 0.0);
    assert_eq!(recording_tracer(f64::NAN).0.sample_ratio(), 0.0);
}

#[test]
fn an_unsampled_message_records_nothing() {
    let (tracer, recorder) = recording_tracer(0.0);
    assert!(tracer.start(SUBMIT_SPAN, ids::new_id(), SpanKind::Internal).is_none());
    assert!(recorder.spans().is_empty());
}

#[test]
fn a_span_without_a_message_follows_the_ratio_too() {
    let started = |ratio, attempts: usize| {
        let (tracer, _) = recording_tracer(ratio);
        (0..attempts).filter_map(|_| tracer.start_unattached(WEBHOOK_DELIVER_SPAN, SpanKind::Client)).count()
    };
    assert_eq!(started(0.0, 200), 0);
    assert_eq!(started(1.0, 200), 200);
    assert_eq!(started(0.5, 4000), 2000);
}
