use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use eggmail_core::clock::Clock as _;
use eggmail_server::tls_reports::{COMPLETION_GRACE, MAX_ATTEMPTS, MAX_REPORT_AGE_DAYS};
use eggmail_testkit::{ManualClock, Random, RecordedRequest, ScriptedHttps, StaticDns, accelerated, https_response};
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;
use uuid::Uuid;

use crate::stores::{DAY, HOUR, MINUTE, TestStore};
use crate::tls_reports::{Reporting, attached_report, record_expired_certificate, record_success, unpacked_report};

const FIRST_DAY: OffsetDateTime = datetime!(2026-11-01 00:00 UTC);
const DAYS: i64 = 30;
const DOMAINS: i64 = 8;
const RUN_EVERY_HOURS: i64 = 6;
const RESTART_DAY: i64 = 11;
const SENDER_AWAY_FROM: i64 = 14;
const SENDER_BACK_ON: i64 = 22;

const SHORT_OUTAGE: i64 = 1;
const LONG_OUTAGE: i64 = 3;
const RECORD_REMOVED: i64 = 5;
const RECORD_REMOVED_ON: i64 = 9;

type ReportKey = (i64, String);
type Sessions = (i64, i64);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Received {
    key: ReportKey,
    sessions: Sessions,
    at: OffsetDateTime,
}

#[derive(Default)]
struct Endpoint {
    accepted: Vec<Received>,
    refused: Vec<Received>,
}

fn hours(count: i64) -> time::Duration {
    time::Duration::hours(count)
}

fn day_of(at: OffsetDateTime) -> i64 {
    (at.date() - FIRST_DAY.date()).whole_days()
}

fn domain(number: i64) -> String {
    format!("d{number}.example")
}

fn is_down(host: &str, at: OffsetDateTime) -> bool {
    let hours_in = (at - FIRST_DAY).whole_hours();
    (host.contains(&domain(SHORT_OUTAGE)) && (4 * 24..4 * 24 + 14).contains(&hours_in))
        || (host.contains(&domain(LONG_OUTAGE)) && (8 * 24..11 * 24).contains(&hours_in))
}

fn received(report: &Value, at: OffsetDateTime) -> Received {
    let time_of = |name: &str| {
        let text = report["date-range"][name].as_str().expect("a time");
        OffsetDateTime::parse(text, &Rfc3339).expect("a time in the documented form")
    };
    let (start, end) = (time_of("start-datetime"), time_of("end-datetime"));
    assert_eq!((start.time(), end - start), (time::Time::MIDNIGHT, hours(24) - time::Duration::SECOND));
    let policies = report["policies"].as_array().expect("a list of policies");
    let total = |name: &str| policies.iter().filter_map(|policy| policy["summary"][name].as_i64()).sum();
    let domain = policies[0]["policy"]["policy-domain"].as_str().expect("a domain").to_owned();
    Received {
        key: (day_of(start), domain),
        sessions: (total("total-successful-session-count"), total("total-failure-session-count")),
        at,
    }
}

fn answer(endpoint: &Mutex<Endpoint>, clock: &ManualClock, request: &RecordedRequest) -> u16 {
    let now = clock.now();
    let report = received(&unpacked_report(&request.body), now);
    let mut endpoint = endpoint.lock().unwrap_or_else(PoisonError::into_inner);
    if is_down(&request.url, now) {
        endpoint.refused.push(report);
        500
    } else {
        endpoint.accepted.push(report);
        200
    }
}

fn reporting_on(store: TestStore, endpoint: &Arc<Mutex<Endpoint>>) -> Reporting {
    let dns = Arc::new(StaticDns::default());
    for number in 0..DOMAINS {
        let domain = domain(number);
        let address = if number % 2 == 0 {
            format!("mailto:tlsrpt@{domain}")
        } else {
            format!("https://reports.{domain}/tlsrpt")
        };
        dns.txt(&format!("_smtp._tls.{domain}"), &format!("v=TLSRPTv1; rua={address}"));
    }

    let (endpoint, clock) = (Arc::clone(endpoint), Arc::clone(&store.clock));
    let https = ScriptedHttps::answering(move |request| {
        Ok(https_response(answer(&endpoint, &clock, request), "", ""))
    });
    Reporting { store, dns, https }
}

fn first_run_after(day: i64) -> OffsetDateTime {
    let run = FIRST_DAY + hours((day + 1) * 24 + RUN_EVERY_HOURS);
    let away_from = FIRST_DAY + hours(SENDER_AWAY_FROM * 24 + RUN_EVERY_HOURS);
    let back_at = FIRST_DAY + hours(SENDER_BACK_ON * 24 + RUN_EVERY_HOURS);
    if (away_from..back_at).contains(&run) { back_at } else { run }
}

fn expected_arrival(day: i64, number: i64) -> Option<OffsetDateTime> {
    let run = first_run_after(day);
    let is_too_old = day < day_of(run - COMPLETION_GRACE) - MAX_REPORT_AGE_DAYS;
    let was_given_up = number == LONG_OUTAGE && (day == 7 || day == 8);
    let is_not_wanted = number == RECORD_REMOVED && day >= RECORD_REMOVED_ON - 1;
    if is_too_old || was_given_up || is_not_wanted {
        return None;
    }

    Some(match (number, day) {
        (SHORT_OUTAGE, 3) => FIRST_DAY + hours(4 * 24 + 18),
        (LONG_OUTAGE, 9) => FIRST_DAY + hours(11 * 24),
        _ => run,
    })
}

struct MailedReports {
    seen: HashSet<Uuid>,
    received: Vec<Received>,
}

impl MailedReports {
    async fn collect(&mut self, store: &TestStore) {
        for delivery in store.claim_deliveries().await {
            if self.seen.insert(delivery.message_id) {
                let raw = store.queued_message(delivery.message_id).await;
                self.received.push(received(&attached_report(raw.as_bytes()).1, store.now()));
            }
        }
    }
}

async fn only_open_or_retried_days_are_left(store: &TestStore) {
    let buckets = store.config.tls_report_buckets(i64::MAX, 100_000).await.expect("the counters are readable");
    let yesterday = (store.now().date() - OffsetDateTime::UNIX_EPOCH.date()).whole_days() - 1;
    let forgotten = buckets.iter().find(|bucket| bucket.day < yesterday && bucket.attempts == 0);
    assert_eq!(forgotten, None);
}

on_both_stores! {
    async fn every_day_of_a_month_is_reported_once_with_its_own_counts(store) {
        store.clock.set_wall_clock(FIRST_DAY);
        let seed = accelerated::seed(8460);
        let mut random = Random::new(seed);
        let endpoint = Arc::new(Mutex::new(Endpoint::default()));
        let mut reporting = reporting_on(store, &endpoint);
        let mut process = reporting.start();
        let mut mailed = MailedReports { seen: HashSet::new(), received: Vec::new() };
        let mut counted: BTreeMap<ReportKey, Sessions> = BTreeMap::new();

        for hour in 0..DAYS * 24 {
            let (day, hour_of_day) = (hour / 24, hour % 24);
            reporting.store.pass(30 * MINUTE);
            let of_every_domain = (0..DOMAINS).filter(|_| hour_of_day == 0);
            let some = (0..random.below(4)).map(|_| i64::try_from(random.below(8)).expect("a small number"));
            for number in of_every_domain.chain(some.collect::<Vec<_>>()) {
                let sessions = counted.entry((day, domain(number))).or_default();
                if random.chance(5) {
                    record_expired_certificate(&process.collector, &domain(number));
                    sessions.1 += 1;
                } else {
                    record_success(&process.collector, &domain(number));
                    sessions.0 += 1;
                }
            }
            reporting.store.pass(30 * MINUTE);

            if (day, hour_of_day) == (RECORD_REMOVED_ON, 0) {
                reporting.dns.remove(&format!("_smtp._tls.{}", domain(RECORD_REMOVED)));
            }

            if (day, hour_of_day) == (RESTART_DAY, 12) {
                process.flush().await;
                reporting = Reporting { store: reporting.store.reopen().await, ..reporting };
                process = reporting.start();
            }

            if (SENDER_AWAY_FROM..SENDER_BACK_ON).contains(&day) {
                process.flush().await;
            } else if (hour + 1) % RUN_EVERY_HOURS == 0 {
                process.run().await;
                mailed.collect(&reporting.store).await;
                only_open_or_retried_days_are_left(&reporting.store).await;
            }
        }

        reporting.store.pass(6 * HOUR);
        process.run().await;
        mailed.collect(&reporting.store).await;

        let endpoint = endpoint.lock().unwrap_or_else(PoisonError::into_inner);
        let mut arrived: Vec<Received> = mailed.received.iter().chain(&endpoint.accepted).cloned().collect();
        arrived.sort_by(|one, other| one.key.cmp(&other.key));
        let expected: Vec<Received> = counted
            .iter()
            .filter_map(|(key, sessions)| {
                let number = (0..DOMAINS).find(|number| domain(*number) == key.1).expect("a known domain");
                let at = expected_arrival(key.0, number)?;
                Some(Received { key: key.clone(), sessions: *sessions, at })
            })
            .collect();
        assert_eq!(arrived, expected, "seed {seed}");
        assert_eq!(arrived.len(), 202);

        let refused = |number, day| {
            let key = (day, domain(number));
            i64::try_from(endpoint.refused.iter().filter(|report| report.key == key).count()).expect("a small number")
        };
        assert_eq!([7, 8, 9].map(|day| refused(LONG_OUTAGE, day)), [MAX_ATTEMPTS, MAX_ATTEMPTS, 3]);
        assert_eq!(refused(SHORT_OUTAGE, 3), 2);
        assert_eq!(i64::try_from(endpoint.refused.len()), Ok(2 * MAX_ATTEMPTS + 5));
        drop(endpoint);
        let left = reporting.store.config.tls_report_buckets(i64::MAX, 100).await.expect("the counters are readable");
        assert!(left.is_empty(), "{left:?}");
        assert_eq!(reporting.store.now(), FIRST_DAY + 30 * DAY + 6 * HOUR);
    }
}
