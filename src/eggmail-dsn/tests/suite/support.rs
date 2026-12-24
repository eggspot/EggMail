use std::sync::Arc;

use eggmail_core::EmailAddress;
use eggmail_dsn::{DeliveryAction, DeliveryReport, InboundReport, KeyRing, ReportedRecipient};
use eggmail_mime::limits::MimeLimits;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

pub(crate) const NOW: OffsetDateTime = datetime!(2026-10-12 08:00 UTC);
pub(crate) const ORIGINAL: &[u8] = b"From: sender@example.org\r\n\
    To: rcpt@dest.example\r\n\
    Subject: Hello\r\n\
    Message-ID: <abc@example.org>\r\n\
    \r\n\
    Body line 1\r\n\
    Body line 2\r\n";

pub(crate) fn ring(keys: &[(u8, Vec<u8>)], active_id: u8) -> Arc<KeyRing> {
    Arc::new(KeyRing::new(keys, active_id).expect("a valid ring"))
}

pub(crate) fn fresh_ring() -> Arc<KeyRing> {
    ring(&[(1, KeyRing::generate_key())], 1)
}

pub(crate) fn counting_key() -> Vec<u8> {
    (0..32).collect()
}

pub(crate) fn email(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).expect("a valid address")
}

pub(crate) fn recipient(address: &str, status: &str, diagnostic: &str) -> ReportedRecipient {
    ReportedRecipient {
        diagnostic: Some(diagnostic.to_owned()),
        remote_mta: Some("mx.dest.example".to_owned()),
        last_attempt: Some(NOW - Duration::MINUTE),
        will_retry_until: Some(NOW + Duration::DAY),
        ..ReportedRecipient::new(email(address), status)
    }
}

pub(crate) fn report_about(recipients: Vec<ReportedRecipient>, original: &[u8]) -> DeliveryReport<'_> {
    let arrived_at = NOW - Duration::hours(2);
    let to = email("sender@example.org");
    DeliveryReport {
        token: Some("fixedtoken".to_owned()),
        ..DeliveryReport::new("mx.eggmail.test", to, DeliveryAction::Failed, recipients, original, arrived_at, NOW)
    }
}

pub(crate) fn failure_report(diagnostic: &str) -> DeliveryReport<'static> {
    report_about(vec![recipient("rcpt@dest.example", "5.1.1", diagnostic)], ORIGINAL)
}

pub(crate) fn bytes_of(report: &DeliveryReport<'_>) -> Vec<u8> {
    report.to_bytes().expect("a report with recipients")
}

pub(crate) fn read_report(message: &[u8]) -> InboundReport {
    InboundReport::parse(message, &MimeLimits::default())
}
