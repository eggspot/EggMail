use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eggmail_core::Clock;
use eggmail_testkit::{Random, https_response};
use eggmail_tls::TlsFailure;
use eggmail_tls::mta_sts::{MtaStsMode, MtaStsOptions, MtaStsSource};

use crate::mta_sts_policies::{Rig, body, mode_of, mx_of};

const SECOND: Duration = Duration::from_secs(1);
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86_400);

#[tokio::test]
async fn a_policy_is_checked_daily_and_applies_until_its_age_after_the_last_fetch() {
    let rig = Rig::new();
    rig.publish("v1");
    rig.serve(body("enforce", "mail.example.com", 30 * DAY));
    for _ in 0..60 * 24 {
        assert_eq!(mode_of(&rig.find().await), Some(MtaStsMode::Enforce));
        rig.clock.advance(HOUR);
    }

    let fetches = rig.https.request_count();
    assert!((60..=61).contains(&fetches), "{fetches} fetches in 60 days");

    rig.publish("v2");
    assert_eq!(rig.find().await.source, MtaStsSource::Fetched);
    rig.stop_serving();
    let mut elapsed = Duration::ZERO;
    for age in [DAY, 10 * DAY, 25 * DAY, 30 * DAY - SECOND] {
        rig.clock.advance(age - elapsed);
        elapsed = age;

        let found = rig.find().await;

        assert_eq!((found.source, mode_of(&found)), (MtaStsSource::Cache, Some(MtaStsMode::Enforce)));
        assert_eq!(found.failure, Some(TlsFailure::StsPolicyFetchError));
    }

    rig.clock.advance(SECOND);
    let gone = rig.find().await;
    assert_eq!((gone.source, gone.policy.is_none()), (MtaStsSource::None, true));
    assert_eq!(rig.policies.cached_policy_count(), 0);
}

#[tokio::test]
async fn new_ids_apply_at_once_and_a_vanished_record_keeps_the_last_policy_for_its_age() {
    let rig = Rig::new();
    for version in 1..=20 {
        let mx = format!("mx{version}.example.com");
        rig.publish(&format!("v{version}"));
        rig.serve(body("enforce", &mx, 7 * DAY));

        let found = rig.find().await;

        assert_eq!((found.source, mx_of(&found)), (MtaStsSource::Fetched, vec![mx.as_str()]));
        rig.clock.advance(7 * HOUR);
    }

    let fetches = rig.https.request_count();
    rig.dns.remove("_mta-sts.example.com");
    rig.clock.advance(7 * DAY - 7 * HOUR - SECOND);
    assert_eq!(rig.find().await.source, MtaStsSource::Cache);
    rig.clock.advance(SECOND);
    assert_eq!(rig.find().await.source, MtaStsSource::None);
    assert_eq!(rig.https.request_count(), fetches);
}

#[tokio::test]
async fn a_failing_policy_host_is_asked_at_most_once_per_waiting_time() {
    let rig = Rig::new();
    rig.publish("v1");
    rig.stop_serving();
    let minutes = 2 * 24 * 60;
    for _ in 0..minutes {
        assert!(rig.find().await.active_policy().is_none());
        rig.clock.advance(MINUTE);
    }

    assert!(rig.https.request_count().abs_diff(minutes / 5) <= 2, "{} requests", rig.https.request_count());
}

#[tokio::test]
async fn the_cache_stays_within_its_size_and_serves_nothing_expired_over_a_busy_month() {
    const CAPACITY: usize = 500;
    const DOMAINS: usize = 2000;
    let max_age_of = |number: usize| [HOUR, DAY, 7 * DAY, 30 * DAY][number % 4];
    let options = MtaStsOptions { max_cached_policies: CAPACITY, ..MtaStsOptions::default() };
    let rig = Rig::with_options(options);
    for number in 0..DOMAINS {
        rig.dns.txt(&format!("_mta-sts.d{number}.example"), "v=STSv1; id=v1");
    }

    let fetched_at: Arc<Mutex<HashMap<usize, Duration>>> = Arc::default();
    let (clock, log) = (Arc::clone(&rig.clock), Arc::clone(&fetched_at));
    rig.https.answer_with(move |request| {
        let host = request.url.trim_start_matches("https://mta-sts.d");
        let number: usize = host.split('.').next().and_then(|number| number.parse().ok()).expect("a number");
        log.lock().expect("a lock").insert(number, clock.monotonic());
        Ok(https_response(200, "text/plain", body("enforce", &format!("mail.d{number}.example"), max_age_of(number))))
    });

    let mut random = Random::new(8461);
    let (mut hits, mut lookups) = (0, 0);
    for _ in 0..24 * 30 {
        rig.clock.advance(HOUR);
        for _ in 0..40 {
            let number = if random.chance(2) { random.below(100) } else { random.below(DOMAINS) };
            let found = rig.policies.find(&format!("d{number}.example")).await;
            lookups += 1;
            assert_eq!(mx_of(&found), [format!("mail.d{number}.example")]);
            if found.source == MtaStsSource::Cache {
                hits += 1;
                let age = rig.clock.monotonic() - fetched_at.lock().expect("a lock")[&number];
                assert!(age < max_age_of(number).min(DAY), "d{number}: a policy {age:?} old came from the cache");
            }
        }

        assert!(rig.policies.cached_policy_count() <= CAPACITY);
    }

    assert!(hits > lookups / 10, "{hits} hits of {lookups} lookups");
}
