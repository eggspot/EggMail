use std::time::Duration;

use DomainStatus::{Failed, Pending, TemporaryFailure, Verified, Verifying};
use RecordsCheck::{AllCorrect, DnsTemporaryFailure, NotCorrect};
use eggmail_policy::{RecordsCheck, VerificationOptions, VerificationSchedule};
use eggmail_storage::records::{Domain, DomainStatus};
use time::OffsetDateTime;

use crate::support::{DAY, HOUR, MINUTE, NOW, SECOND, domain};

type Before = (DomainStatus, i64, Duration, Option<Duration>, bool);
type After = (DomainStatus, i64, bool, bool, Duration);

fn schedule() -> VerificationSchedule {
    VerificationSchedule::new(VerificationOptions::default()).expect("valid options")
}

fn failing(status: DomainStatus, failures: i64, since: Option<OffsetDateTime>) -> Domain {
    Domain { consecutive_failures: failures, temporary_failure_since: since, ..domain("example.com", status) }
}

fn assert_transitions(cases: &[(Before, RecordsCheck, After)]) {
    for (before, check, after) in cases {
        let (status, failures, age, failing_for, sending_paused) = *before;
        let domain = Domain {
            created_at: NOW - age,
            sending_paused,
            ..failing(status, failures, failing_for.map(|failing_for| NOW - failing_for))
        };
        let next = schedule().after_check(&domain, *check, NOW, None);
        let actual = (
            next.status,
            next.consecutive_failures,
            next.temporary_failure_since.is_some(),
            next.sending_paused,
            next.next_check_at,
        );
        let (status, failures, is_failing, is_paused, next_check_in) = *after;
        let expected = (status, failures, is_failing, is_paused, Some(NOW + next_check_in));
        assert_eq!(actual, expected, "{before:?} after {check:?}");
    }
}

#[test]
fn an_unverified_domain_is_checked_less_often_as_it_ages() {
    let ninety_seconds = 90 * SECOND;
    let almost = 14 * MINUTE + 54 * SECOND;
    let verifying = |age, next| ((Verifying, 3, age, None, false), NotCorrect, (Verifying, 4, false, false, next));
    assert_transitions(&[
        ((Pending, 0, MINUTE, None, false), NotCorrect, (Verifying, 1, false, false, ninety_seconds)),
        ((Pending, 0, MINUTE, None, false), AllCorrect, (Verified, 0, false, false, DAY)),
        verifying(10 * MINUTE, ninety_seconds),
        verifying(almost, ninety_seconds),
        verifying(15 * MINUTE, 15 * MINUTE),
        verifying(16 * HOUR, 15 * MINUTE),
        verifying(DAY + almost, 15 * MINUTE),
        verifying(DAY + 15 * MINUTE, HOUR),
        verifying(5 * DAY, HOUR),
        ((Verifying, 5, 30 * MINUTE, None, false), AllCorrect, (Verified, 0, false, false, DAY)),
        ((Verifying, 5, 9 * DAY, None, false), AllCorrect, (Verified, 0, false, false, DAY)),
    ]);
}

#[test]
fn a_dns_problem_never_makes_anything_worse() {
    let soon = 5 * MINUTE;
    let long_ago = Some(100 * HOUR);
    assert_transitions(&[
        ((Pending, 0, MINUTE, None, false), DnsTemporaryFailure, (Verifying, 0, false, false, soon)),
        ((Verifying, 2, 30 * MINUTE, None, false), DnsTemporaryFailure, (Verifying, 2, false, false, soon)),
        ((Verified, 1, 20 * DAY, None, false), DnsTemporaryFailure, (Verified, 1, false, false, soon)),
        (
            (TemporaryFailure, 4, 20 * DAY, long_ago, false),
            DnsTemporaryFailure,
            (TemporaryFailure, 4, true, false, soon),
        ),
        ((Failed, 9, 20 * DAY, long_ago, true), DnsTemporaryFailure, (Failed, 9, true, true, soon)),
    ]);
}

#[test]
fn a_verified_domain_fails_only_after_two_bad_checks_in_a_row() {
    assert_transitions(&[
        ((Verified, 0, 20 * DAY, None, false), AllCorrect, (Verified, 0, false, false, DAY)),
        ((Verified, 0, 20 * DAY, None, false), NotCorrect, (Verified, 1, false, false, 15 * MINUTE)),
        ((Verified, 1, 20 * DAY, None, false), NotCorrect, (TemporaryFailure, 2, true, false, HOUR)),
        ((Verified, 1, 20 * DAY, None, false), AllCorrect, (Verified, 0, false, false, DAY)),
    ]);
}

#[test]
fn a_failing_domain_keeps_sending_for_three_days() {
    let failing = |failing_for| (TemporaryFailure, 2, 20 * DAY, failing_for, false);
    let still_failing = (TemporaryFailure, 3, true, false, HOUR);
    let failed = (Failed, 3, true, true, DAY);
    assert_transitions(&[
        (failing(Some(10 * HOUR)), AllCorrect, (Verified, 0, false, false, DAY)),
        (failing(Some(10 * HOUR)), NotCorrect, still_failing),
        (failing(Some(71 * HOUR + 59 * MINUTE)), NotCorrect, still_failing),
        (failing(Some(72 * HOUR)), NotCorrect, failed),
        (failing(Some(100 * HOUR)), NotCorrect, failed),
        (failing(None), NotCorrect, still_failing),
    ]);
}

#[test]
fn a_failed_domain_recovers_by_itself_and_a_pause_by_hand_stays() {
    let long_ago = Some(100 * HOUR);
    assert_transitions(&[
        ((Failed, 9, 20 * DAY, long_ago, true), AllCorrect, (Verified, 0, false, false, DAY)),
        ((Failed, 9, 20 * DAY, long_ago, true), NotCorrect, (Failed, 10, true, true, DAY)),
        ((Verified, 0, 20 * DAY, None, true), AllCorrect, (Verified, 0, false, true, DAY)),
        ((TemporaryFailure, 2, 20 * DAY, Some(5 * HOUR), true), AllCorrect, (Verified, 0, false, true, DAY)),
    ]);
}

#[test]
fn an_outage_leads_from_verified_through_failing_to_failed_and_back() {
    let schedule = schedule();
    let mut domain = domain("example.com", Verified);
    let mut statuses = vec![domain.status];
    let mut checked_at = NOW;
    while domain.status != Failed {
        checked_at = domain.next_check_at.expect("a next check");
        assert!(checked_at - NOW < 10 * DAY, "the domain never fails");
        domain = schedule.after_check(&domain, NotCorrect, checked_at, Some("DKIM TXT missing"));
        statuses.push(domain.status);
    }
    statuses.dedup();
    assert_eq!(statuses, [Verified, TemporaryFailure, Failed]);
    assert!(domain.sending_paused);
    assert_eq!(domain.last_error.as_deref(), Some("DKIM TXT missing"));
    assert_eq!(domain.last_checked_at, Some(checked_at));
    let failing_for = checked_at - domain.temporary_failure_since.expect("still failing");
    assert!(failing_for >= 72 * HOUR && failing_for <= 73 * HOUR, "{failing_for}");

    let recovered_at = domain.next_check_at.expect("a next check");
    domain = schedule.after_check(&domain, AllCorrect, recovered_at, None);
    assert_eq!(domain.status, Verified);
    assert!(!domain.sending_paused);
    assert_eq!((domain.temporary_failure_since, domain.last_error), (None, None));
    assert_eq!(domain.next_check_at, Some(recovered_at + DAY));
}

#[test]
fn the_start_of_a_failure_is_kept_through_later_checks() {
    let schedule = schedule();
    let entered = schedule.after_check(&failing(Verified, 1, None), NotCorrect, NOW, None);
    let later = schedule.after_check(&entered, NotCorrect, NOW + HOUR, None);
    let failed = schedule.after_check(&later, NotCorrect, NOW + 72 * HOUR, None);
    for domain in [&entered, &later, &failed] {
        assert_eq!(domain.temporary_failure_since, Some(NOW));
    }
    assert_eq!(failed.status, Failed);
}

#[test]
fn a_new_domain_gets_ten_quick_checks_and_then_one_every_quarter_of_an_hour() {
    let schedule = schedule();
    let (mut quick, mut medium, mut slow) = (0, 0, 0);
    let mut now = NOW;
    while now - NOW < DAY + 15 * MINUTE + 3 * HOUR {
        let interval = schedule.unverified_interval(NOW, now);
        match interval {
            _ if interval == 90 * SECOND => quick += 1,
            _ if interval == 15 * MINUTE => medium += 1,
            _ => slow += 1,
        }
        now += interval;
    }
    assert_eq!((quick, medium, slow), (10, 96, 3));
    assert_eq!(schedule.first_check_at(NOW), NOW + 90 * SECOND);
}

#[test]
fn checking_on_demand_is_limited_to_once_in_thirty_seconds() {
    let cases = [(None, 0), (Some(-100), 0), (Some(-29), 1), (Some(-30), 0), (Some(-31), 0), (Some(5), 0)];
    for (checked, expected_seconds) in cases {
        let checked_at = checked.map(|seconds| NOW + time::Duration::seconds(seconds));
        let wait = schedule().wait_before_verify_now(checked_at, NOW);
        assert_eq!(wait, Duration::from_secs(expected_seconds), "{checked:?}");
    }
}

#[test]
fn the_grace_period_and_the_intervals_can_be_configured() {
    let options = VerificationOptions {
        temporary_failure_grace: HOUR,
        verified_interval: 6 * HOUR,
        failures_until_temporary_failure: 3,
        temporary_failure_interval: 10 * MINUTE,
        ..VerificationOptions::default()
    };
    let schedule = VerificationSchedule::new(options).expect("valid options");
    let check = |domain: &Domain, check| schedule.after_check(domain, check, NOW, None);
    assert_eq!(check(&failing(Verified, 1, None), NotCorrect).status, Verified);
    let third = check(&failing(Verified, 2, None), NotCorrect);
    assert_eq!((third.status, third.next_check_at), (TemporaryFailure, Some(NOW + 10 * MINUTE)));
    assert_eq!(check(&failing(TemporaryFailure, 3, Some(NOW - 61 * MINUTE)), NotCorrect).status, Failed);
    assert_eq!(check(&failing(Verified, 1, None), AllCorrect).next_check_at, Some(NOW + 6 * HOUR));
}

#[test]
fn the_last_error_stays_until_a_check_succeeds() {
    let domain = Domain { last_error: Some("old error".to_owned()), ..domain("example.com", Verified) };
    let error_after = |check, error| schedule().after_check(&domain, check, NOW, error).last_error;
    assert_eq!(error_after(DnsTemporaryFailure, None).as_deref(), Some("old error"));
    assert_eq!(error_after(NotCorrect, Some("new")).as_deref(), Some("new"));
    assert_eq!(error_after(AllCorrect, Some("ignored")), None);
}

#[test]
fn impossible_options_are_refused() {
    let default = VerificationOptions::default;
    let refused = [
        VerificationOptions { verified_interval: Duration::ZERO, ..default() },
        VerificationOptions { failures_until_temporary_failure: 0, ..default() },
    ];
    for options in refused {
        assert!(VerificationSchedule::new(options.clone()).is_err(), "{options:?}");
    }
}
