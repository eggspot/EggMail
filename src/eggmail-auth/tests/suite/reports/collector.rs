use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use eggmail_auth::dmarc::{AlignmentMode, DmarcPolicy};
use eggmail_auth::reports::{
    AggregateCollector, AggregateReport, CollectorOptions, PolicyOverride, PolicyOverrideReason, XmlLayout,
};
use eggmail_auth::spf::{SpfIdentity, SpfStatus};
use eggmail_testkit::ManualClock;
use time::macros::{date, datetime};

use crate::reports::schema::assert_follows_schema;
use crate::reports::support::{
    DAY_1, DAY_2, ReceivedMessage, dkim_outcome, message_count, spf_result,
};

fn collector_with(options: CollectorOptions) -> AggregateCollector {
    AggregateCollector::new(options, Arc::new(ManualClock::starting_at(DAY_2 + Duration::from_secs(3600))))
}

fn collector() -> AggregateCollector {
    collector_with(CollectorOptions {
        organization_name: "EggMail Test".to_owned(),
        contact_email: "dmarc@mx.test".to_owned(),
        ..CollectorOptions::default()
    })
}

fn only_report(collector: &AggregateCollector) -> AggregateReport {
    let mut pending = collector.drain_all();
    assert_eq!(pending.len(), 1);
    pending.remove(0).report
}

fn from_ip(source_ip: &'static str) -> ReceivedMessage {
    ReceivedMessage { source_ip, ..ReceivedMessage::default() }
}

#[tokio::test]
async fn identical_messages_are_counted_in_one_record() {
    let collector = collector();
    for minute in 0..5 {
        let received_at = DAY_1 + Duration::from_secs(minute * 60);
        assert!(ReceivedMessage { received_at, ..ReceivedMessage::default() }.add_to(&collector).await);
    }

    let report = only_report(&collector);

    let [record] = report.records.as_slice() else { panic!("not one record: {report:?}") };
    assert_eq!((record.count, record.source_ip.as_str()), (5, "203.0.113.5"));
    assert_eq!((record.header_from.as_str(), record.envelope_from.as_str()), ("example.com", "example.com"));
    assert_eq!((record.is_dkim_aligned, record.is_spf_aligned), (false, true));
    assert_eq!(record.disposition, DmarcPolicy::None);
    assert_eq!(record.spf_results.len(), 1);
    assert_eq!(record.spf_results[0].status, SpfStatus::Pass);
    assert_eq!(record.spf_results[0].identity, SpfIdentity::MailFrom);
}

#[tokio::test]
async fn records_differ_by_source_disposition_and_identifiers() {
    let collector = collector();
    let messages = [
        from_ip("203.0.113.5"),
        from_ip("203.0.113.6"),
        from_ip("2001:db8::1"),
        ReceivedMessage { spf: spf_result(SpfStatus::Fail, "evil.net"), ..ReceivedMessage::default() },
        ReceivedMessage { envelope_to: Some("Rcpt.Example"), ..ReceivedMessage::default() },
        ReceivedMessage { dkim: vec![dkim_outcome("example.com", "s1", true)], ..ReceivedMessage::default() },
    ];
    for message in messages {
        message.add_to(&collector).await;
    }

    let records = only_report(&collector).records;

    assert_eq!(records.len(), 6);
    assert!(records.iter().any(|record| record.source_ip == "2001:db8::1"));
    assert!(records.iter().any(|record| record.disposition == DmarcPolicy::Reject));
    assert!(records.iter().any(|record| record.envelope_to.as_deref() == Some("rcpt.example")));
    assert!(records.iter().any(|record| record.dkim_results.len() == 1 && record.is_dkim_aligned));
}

#[tokio::test]
async fn the_same_message_in_another_notation_is_the_same_record() {
    let (first, second) = (dkim_outcome("a.example", "1", true), dkim_outcome("b.example", "2", false));
    let with_dkim = |source_ip, dkim| ReceivedMessage { source_ip, dkim, ..ReceivedMessage::default() };
    let collector = collector();
    with_dkim("::ffff:203.0.113.5", vec![first.clone(), second.clone()]).add_to(&collector).await;
    with_dkim("203.0.113.5", vec![second.clone(), first, second]).add_to(&collector).await;

    let records = only_report(&collector).records;

    assert_eq!(records.len(), 1);
    assert_eq!((records[0].count, records[0].source_ip.as_str()), (2, "203.0.113.5"));
    assert_eq!(records[0].dkim_results.len(), 2);
}

#[tokio::test]
async fn names_with_separator_characters_stay_different_records() {
    let collector = collector();
    for (domain, selector) in [("a/b", "c"), ("a", "b/c"), ("a|b", "c")] {
        let dkim = vec![dkim_outcome(domain, selector, true)];
        ReceivedMessage { dkim, ..ReceivedMessage::default() }.add_to(&collector).await;
    }

    assert_eq!(only_report(&collector).records.len(), 3);
}

#[tokio::test]
async fn every_utc_day_has_its_own_report() {
    let collector = collector();
    let times = [DAY_1, datetime!(2026-10-11 23:59 UTC), datetime!(2026-10-12 1:00 +3), DAY_2];
    for received_at in times {
        ReceivedMessage { received_at, ..ReceivedMessage::default() }.add_to(&collector).await;
    }

    assert_eq!(collector.pending_report_count(), 2);
    let reports = collector.drain_all();
    assert_eq!(reports.iter().map(|pending| message_count(&pending.report)).collect::<Vec<_>>(), [3, 1]);
    assert_eq!(reports[0].report.metadata.begin, datetime!(2026-10-11 0:00 UTC));
    assert_eq!(reports[0].report.metadata.end, datetime!(2026-10-11 23:59:59 UTC));
}

#[tokio::test]
async fn only_finished_days_are_drained_until_everything_is_asked_for() {
    let collector = collector();
    for received_at in [DAY_1, DAY_2] {
        ReceivedMessage { received_at, ..ReceivedMessage::default() }.add_to(&collector).await;
    }

    assert!(collector.drain_before(date!(2026-10-11)).is_empty());
    assert_eq!(collector.drain_completed().len(), 1);
    assert!(collector.drain_completed().is_empty());
    assert_eq!(collector.pending_report_count(), 1);
    assert_eq!(collector.drain_all().len(), 1);
    assert_eq!(collector.pending_report_count(), 0);
}

#[tokio::test]
async fn a_report_carries_its_metadata_policy_and_destinations() {
    let collector = collector();
    ReceivedMessage::default().add_to(&collector).await;

    let pending = collector.drain_all().remove(0);

    let (metadata, policy) = (&pending.report.metadata, &pending.report.published_policy);
    assert_eq!(metadata.organization_name, "EggMail Test");
    assert_eq!(metadata.contact_email, "dmarc@mx.test");
    assert!(metadata.report_id.ends_with("@example.com"), "{}", metadata.report_id);
    assert_eq!(policy.domain, "example.com");
    assert_eq!((policy.policy, policy.subdomain_policy), (DmarcPolicy::Reject, DmarcPolicy::Quarantine));
    assert_eq!((policy.dkim_alignment, policy.percentage), (AlignmentMode::Strict, 50));
    let addresses: Vec<Option<&str>> = pending
        .destinations
        .iter()
        .map(|destination| destination.mail_address.as_ref().map(|address| address.as_str()))
        .collect();
    assert_eq!(addresses, [Some("agg@example.com"), Some("other@example.net")]);
    assert_eq!(pending.destinations[0].max_size, Some(5 * 1024 * 1024));
    assert_follows_schema(&pending.report.to_xml(XmlLayout::Indented));
}

#[tokio::test]
async fn subdomain_mail_is_reported_under_the_policy_domain() {
    let collector = collector();
    let from_domain = "news.example.com";
    ReceivedMessage { from_domain, spf: spf_result(SpfStatus::Pass, from_domain), ..ReceivedMessage::default() }
        .add_to(&collector)
        .await;

    let report = only_report(&collector);

    assert_eq!(report.published_policy.domain, "example.com");
    assert_eq!(report.records[0].header_from, from_domain);
}

#[tokio::test]
async fn a_sampled_out_message_carries_the_reason_and_the_weaker_disposition() {
    let collector = collector();
    let spf = spf_result(SpfStatus::Fail, "example.com");
    ReceivedMessage { spf, drawn_percentage: 99, ..ReceivedMessage::default() }.add_to(&collector).await;

    let records = only_report(&collector).records;

    assert_eq!(records[0].disposition, DmarcPolicy::Quarantine);
    let sampled_out = PolicyOverrideReason { kind: PolicyOverride::SampledOut, comment: None };
    assert_eq!(records[0].override_reasons, [sampled_out]);
}

#[tokio::test]
async fn given_override_reasons_are_kept() {
    let reason =
        PolicyOverrideReason { kind: PolicyOverride::MailingList, comment: Some("list.example".to_owned()) };
    let collector = collector();
    ReceivedMessage { override_reasons: vec![reason.clone()], ..ReceivedMessage::default() }
        .add_to(&collector)
        .await;

    assert_eq!(only_report(&collector).records[0].override_reasons, [reason]);
}

#[tokio::test]
async fn messages_without_a_policy_or_a_mail_address_for_reports_are_skipped() {
    let without_address = || ReceivedMessage { policy: "v=DMARC1; p=reject", ..ReceivedMessage::default() };
    let to_a_website = ReceivedMessage {
        policy: "v=DMARC1; p=reject; rua=https://example.com/report",
        ..ReceivedMessage::default()
    };
    let without_policy = ReceivedMessage {
        from_domain: "other.org",
        spf: spf_result(SpfStatus::Pass, "other.org"),
        ..ReceivedMessage::default()
    };
    let collector = collector();
    for message in [without_address(), to_a_website, without_policy] {
        assert!(!message.add_to(&collector).await);
    }

    assert_eq!(collector.pending_report_count(), 0);
    let options = CollectorOptions { collects_without_report_address: true, ..CollectorOptions::default() };
    assert!(without_address().add_to(&collector_with(options)).await);
}

#[tokio::test]
async fn the_record_limit_drops_new_records_and_is_noted_in_the_report() {
    let collector = collector_with(CollectorOptions { max_records_per_report: 3, ..CollectorOptions::default() });
    let sources = ["203.0.113.1", "203.0.113.2", "203.0.113.3", "203.0.113.4", "203.0.113.5", "203.0.113.1"];
    let mut added = Vec::new();
    for source_ip in sources {
        added.push(from_ip(source_ip).add_to(&collector).await);
    }

    assert_eq!(added, [true, true, true, false, false, true]);
    assert_eq!(collector.dropped_observation_count(), 2);
    let report = only_report(&collector);
    assert_eq!((report.records.len(), message_count(&report)), (3, 4));
    assert_eq!(report.records[0].count, 2);
    assert!(report.metadata.errors[0].starts_with("2 messages"));
}

#[tokio::test]
async fn the_report_limit_drops_messages_that_need_a_new_report() {
    let collector = collector_with(CollectorOptions { max_pending_reports: 1, ..CollectorOptions::default() });
    let mut added = Vec::new();
    for received_at in [DAY_1, DAY_2, DAY_1] {
        added.push(ReceivedMessage { received_at, ..ReceivedMessage::default() }.add_to(&collector).await);
    }

    assert_eq!(added, [true, false, true]);
    assert_eq!(collector.dropped_observation_count(), 1);
}

#[tokio::test]
async fn simultaneous_adds_and_drains_lose_nothing() {
    const THREAD_COUNT: u64 = 8;
    const MESSAGES_PER_THREAD: u64 = 2000;
    let collector = collector();
    let messages = [from_ip("203.0.113.5").evaluated().await, from_ip("198.51.100.9").evaluated().await];
    let (drained, are_adders_done) = (AtomicU64::new(0), AtomicBool::new(false));
    let drain = || {
        let count: u64 = collector.drain_all().iter().map(|pending| message_count(&pending.report)).sum();
        drained.fetch_add(count, Ordering::Relaxed);
    };

    std::thread::scope(|threads| {
        threads.spawn(|| {
            while !are_adders_done.load(Ordering::Acquire) {
                drain();
            }
        });
        let adders: Vec<_> = (0..THREAD_COUNT)
            .map(|_| {
                threads.spawn(|| {
                    for message in messages.iter().cycle().take(MESSAGES_PER_THREAD as usize) {
                        assert!(collector.add(&message.observation()));
                    }
                })
            })
            .collect();
        let outcomes: Vec<_> = adders.into_iter().map(|adder| adder.join()).collect();
        are_adders_done.store(true, Ordering::Release);
        assert!(outcomes.iter().all(Result::is_ok));
    });
    drain();

    assert_eq!(drained.load(Ordering::Relaxed), THREAD_COUNT * MESSAGES_PER_THREAD);
}
