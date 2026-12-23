use eggmail_dsn::inbound_report::{MAX_FIELD_CHARACTERS, MAX_RECIPIENTS};
use eggmail_dsn::{DeliveryStatus, FeedbackReport, InboundReport, ReportContent};
use eggmail_mime::MimeLimits;

pub(crate) fn run(input: &[u8]) {
    match InboundReport::parse(input, &MimeLimits::default()).content {
        ReportContent::Unrecognized => {}
        ReportContent::DeliveryStatus(status) => check_delivery_status(&status),
        ReportContent::Feedback(feedback) => check_feedback(&feedback),
    }
}

fn check_delivery_status(status: &DeliveryStatus) {
    check_fields([&status.reporting_mta, &status.original_message_id]);
    assert!(status.recipients.len() <= MAX_RECIPIENTS, "{} recipients", status.recipients.len());
    for recipient in &status.recipients {
        check_field(&recipient.action);
        check_fields([
            &recipient.final_recipient,
            &recipient.original_recipient,
            &recipient.status,
            &recipient.diagnostic,
            &recipient.remote_mta,
            &recipient.will_retry_until,
        ]);
        let verdicts = [recipient.is_permanent_failure(), recipient.is_transient_failure(), recipient.is_delay()];
        assert!(verdicts.iter().filter(|verdict| **verdict).count() <= 1, "{recipient:?} has several verdicts");
    }
}

fn check_feedback(feedback: &FeedbackReport) {
    check_fields([
        &feedback.feedback_type,
        &feedback.original_recipient,
        &feedback.source_ip,
        &feedback.original_message_id,
    ]);
}

fn check_fields<const COUNT: usize>(fields: [&Option<String>; COUNT]) {
    fields.into_iter().flatten().for_each(|field| check_field(field));
}

fn check_field(field: &str) {
    assert!(!field.contains(|c: char| c < ' ' || c == '\u{7F}'), "control character in {field:?}");
    assert!(field.chars().count() <= MAX_FIELD_CHARACTERS, "a field of {} bytes", field.len());
}
