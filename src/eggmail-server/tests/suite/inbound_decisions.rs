use std::net::IpAddr;
use std::sync::Arc;

use eggmail_auth::dmarc::DmarcPolicy;
use eggmail_core::ids;
use eggmail_server::inbound::blocklist::reversed_address;
use eggmail_server::inbound::dmarc_decision::{DmarcFindings, Refusal, decide};
use eggmail_server::inbound::rate_limiter::{InboundRateLimiter, MessagesPerMinute, WindowCounter};
use eggmail_server::inbound::verification_slots::VerificationSlots;
use eggmail_server::ingest::listeners::listener_options;
use eggmail_smtp_server::{ListenerOptions, ListenerRole};
use eggmail_storage::records::InboundDmarcAction::{self, Flag, RecordOnly, Reject};
use eggmail_testkit::ManualClock;

use crate::settings_rig::valid;
use crate::stores::{MINUTE, START, only};

const SETTLED: DmarcFindings = DmarcFindings {
    has_usable_from: true,
    decisive: DmarcPolicy::None,
    is_unsettled: false,
    is_overridden_by_arc: false,
};

fn failed_under(policy: DmarcPolicy) -> DmarcFindings {
    DmarcFindings { decisive: policy, ..SETTLED }
}

fn ip(address: &str) -> IpAddr {
    address.parse().expect("an IP address")
}

type DmarcCase<'a> = (&'a str, DmarcFindings, &'a [InboundDmarcAction], Option<Refusal>, &'a [bool]);

#[test]
fn a_dmarc_failure_is_refused_or_flagged_as_the_domains_ask() {
    let reject = failed_under(DmarcPolicy::Reject);
    let quarantine = failed_under(DmarcPolicy::Quarantine);
    let unsettled = DmarcFindings { is_unsettled: true, ..SETTLED };
    let vouched_for = DmarcFindings { is_overridden_by_arc: true, ..reject };
    let without_from = DmarcFindings { has_usable_from: false, ..SETTLED };
    let cases: [DmarcCase<'_>; 21] = [
        ("no failure", SETTLED, &[Reject], None, &[false]),
        ("no failure", SETTLED, &[Flag], None, &[false]),
        ("reject", reject, &[RecordOnly], None, &[false]),
        ("reject", reject, &[Flag], None, &[true]),
        ("reject", reject, &[Reject], Some(Refusal::Rejected), &[false]),
        ("reject", reject, &[Reject, Reject], Some(Refusal::Rejected), &[false, false]),
        ("reject", reject, &[Reject, RecordOnly], None, &[true, false]),
        ("reject", reject, &[Reject, Flag], None, &[true, true]),
        ("quarantine", quarantine, &[Flag], None, &[true]),
        ("quarantine", quarantine, &[Reject], None, &[true]),
        ("quarantine", quarantine, &[RecordOnly], None, &[false]),
        ("unsettled", unsettled, &[Reject], Some(Refusal::TryLater), &[false]),
        ("unsettled", unsettled, &[Reject, Reject], Some(Refusal::TryLater), &[false, false]),
        ("unsettled", unsettled, &[Reject, RecordOnly], None, &[false, false]),
        ("unsettled", unsettled, &[Flag], None, &[false]),
        ("vouched for", vouched_for, &[Reject], None, &[false]),
        ("vouched for", vouched_for, &[Flag], None, &[false]),
        ("without From", without_from, &[Reject], Some(Refusal::NoUsableFrom), &[false]),
        ("without From", without_from, &[Reject, RecordOnly], None, &[true, false]),
        ("without From", without_from, &[Flag], None, &[true]),
        ("without From", without_from, &[RecordOnly], None, &[false]),
    ];
    for (name, findings, actions, refusal, is_flagged) in cases {
        let decision = decide(findings, actions);
        assert_eq!((decision.refusal, decision.is_flagged.as_slice()), (refusal, is_flagged), "{name}: {actions:?}");
    }
}

#[test]
fn verification_slots_are_shared_out_per_network_and_come_back() {
    let slots = VerificationSlots::new(3, 2);
    let (client, neighbour) = (ip("203.0.113.1"), ip("203.0.113.200"));
    let _first = slots.try_acquire(client).expect("a free slot");
    let second = slots.try_acquire(neighbour).expect("a free slot");
    assert!(slots.try_acquire(client).is_none());
    assert!(!slots.has_free_slot_for(client));
    assert!(!slots.has_free_slot_for(ip("::ffff:203.0.113.7")));

    let _third = slots.try_acquire(ip("198.51.100.1")).expect("a free slot for another network");
    assert!(slots.try_acquire(ip("192.0.2.1")).is_none());
    assert_eq!(slots.in_use(), 3);
    drop(second);
    assert_eq!(slots.in_use(), 2);
    assert!(slots.try_acquire(client).is_some());
}

#[test]
fn a_window_counter_starts_again_each_minute_and_stays_small() {
    let mut counter = WindowCounter::new("remote", 10);
    assert_eq!([counter.add(1, 7), counter.add(1, 7), counter.count(&1, 7)], [1, 2, 2]);
    assert_eq!((counter.count(&1, 8), counter.add(1, 8)), (0, 1));
    for key in 0..500 {
        counter.add(key, 8);
        assert!(counter.len() <= 10, "{}", counter.len());
    }

    assert_eq!(counter.count(&499, 8), 1);
    counter.add(1000, 9);
    assert_eq!(counter.len(), 1);
}

#[test]
fn a_refused_message_uses_up_no_limit() {
    let limiter = InboundRateLimiter::new(Arc::new(ManualClock::starting_at(START)), 100);
    let domain = ids::new_id();
    let limits = MessagesPerMinute { of_domain: 5, of_remote: 1 };
    assert!(limiter.try_count(domain, ip("198.51.100.1"), limits));
    for _ in 0..20 {
        assert!(!limiter.try_count(domain, ip("198.51.100.1"), limits));
    }

    let accepted = (2..=10).filter(|last| limiter.try_count(domain, ip(&format!("198.51.100.{last}")), limits));
    assert_eq!(accepted.count(), 4);
}

#[test]
fn messages_that_arrive_together_never_pass_a_limit() {
    let limiter = InboundRateLimiter::new(Arc::new(ManualClock::starting_at(START)), 1000);
    let domain = ids::new_id();
    let limits = MessagesPerMinute { of_domain: 10, of_remote: 3 };
    let count_from = |thread: usize| {
        let client = ip(&format!("198.51.100.{}", thread % 4 + 1));
        (0..50).filter(|_| limiter.try_count(domain, client, limits)).count()
    };
    let accepted: usize = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..16).map(|thread| scope.spawn(move || count_from(thread))).collect();
        threads.into_iter().map(|thread| thread.join().expect("the thread finishes")).sum()
    });
    assert_eq!(accepted, 10);
}

#[test]
fn a_flood_from_many_addresses_cannot_reset_the_limit_of_a_domain() {
    let clock = Arc::new(ManualClock::starting_at(START));
    let limiter = InboundRateLimiter::new(clock.clone(), 50);
    let (quiet, busy) = (ids::new_id(), ids::new_id());
    let limits = MessagesPerMinute { of_domain: 2, of_remote: 100 };
    let no_limits = MessagesPerMinute { of_domain: 10_000, of_remote: 10_000 };
    assert!(limiter.try_count(quiet, ip("198.51.100.1"), limits));
    assert!(limiter.try_count(quiet, ip("198.51.100.1"), limits));
    for number in 0..500 {
        let client = ip(&format!("10.1.{}.{}", number / 250, number % 250 + 1));
        assert!(limiter.try_count(busy, client, no_limits));
    }

    assert!(limiter.remote_entries() <= 50, "{}", limiter.remote_entries());
    assert_eq!(limiter.domain_entries(), 2);
    assert!(!limiter.allows(quiet, ip("198.51.100.200"), limits));
    clock.advance(MINUTE);
    assert!(limiter.allows(quiet, ip("198.51.100.200"), limits));
}

#[test]
fn a_blocklist_is_asked_for_the_reversed_address() {
    let cases = [
        ("203.0.113.9", "9.113.0.203"),
        ("::ffff:203.0.113.9", "9.113.0.203"),
        ("2001:db8::1", "1.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2"),
        ("0123:4567:89ab:cdef:0123:4567:89ab:cdef", "f.e.d.c.b.a.9.8.7.6.5.4.3.2.1.0.f.e.d.c.b.a.9.8.7.6.5.4.3.2.1.0"),
    ];
    for (address, expected) in cases {
        assert_eq!(reversed_address(ip(address)), expected);
    }
}

#[test]
fn the_port_25_listener_gets_the_inbound_limits_only_when_mail_is_received() {
    let port_25 = |values: &[(&str, &str)]| -> ListenerOptions {
        let listeners = listener_options(&valid(values)).into_iter();
        only(listeners.filter(|listener| listener.role != ListenerRole::Submission && listener.port == 2526).collect())
    };
    let off = port_25(&[]);
    assert_eq!((off.role, off.max_recipients, off.max_message_size), (ListenerRole::Bounce, None, None));

    let on = port_25(&[
        ("Inbound:Enabled", "true"),
        ("Inbound:MaxRecipients", "7"),
        ("Inbound:MaxMessageSize", "1048576"),
        ("Inbound:MaxInFlightBytes", "67108864"),
        ("Inbound:MaxSessionDuration", "00:03:00"),
        ("Smtp:MaxConnections", "100"),
    ]);
    assert_eq!((on.role, on.requires_auth), (ListenerRole::Inbound, false));
    assert_eq!((on.max_recipients, on.max_connections), (Some(8), Some(50)));
    assert_eq!((on.max_message_size, on.max_memory), (Some(1024 * 1024), Some(64 * 1024 * 1024)));
    assert_eq!(on.max_memory_per_network, Some(1024 * 1024 * 45 / 10));
    assert_eq!(on.max_session_duration, Some(3 * MINUTE));
}

#[test]
fn the_submission_listeners_are_the_same_whether_mail_is_received_or_not() {
    let submission = |values: &[(&str, &str)]| -> Vec<String> {
        let listeners = listener_options(&valid(values)).into_iter();
        let submission = listeners.filter(|listener| listener.role == ListenerRole::Submission);
        submission.map(|listener| format!("{listener:?}")).collect()
    };
    let without_inbound = submission(&[]);
    assert!(!without_inbound.is_empty());
    assert_eq!(submission(&[("Inbound:Enabled", "true"), ("Inbound:MaxRecipients", "7")]), without_inbound);
}
