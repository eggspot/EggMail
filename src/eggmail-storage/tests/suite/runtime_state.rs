use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::records::{CounterScope, CounterWindow, DomainRecordCheck, SendingCounter, TlsReportBucket};
use uuid::Uuid;

use crate::configuration::domain;
use crate::harness::{MINUTE, START, TENANT_A, TENANT_B, TestStore, only};

const SECOND: Duration = Duration::from_secs(1);

pub(crate) fn check(
    store: &TestStore,
    domain_id: Uuid,
    key: &str,
    status: &str,
    found: Option<&str>,
) -> DomainRecordCheck {
    DomainRecordCheck {
        domain_id,
        record_key: key.to_owned(),
        status: status.to_owned(),
        found: found.map(str::to_owned),
        checked_at: store.now(),
    }
}

async fn checks_of(store: &TestStore, domain_id: Uuid) -> Vec<DomainRecordCheck> {
    store.config.domain_record_checks(domain_id).await.expect("the checks are readable")
}

async fn replace_checks(store: &TestStore, domain_id: Uuid, checks: &[DomainRecordCheck]) {
    store.config.replace_domain_record_checks(domain_id, checks).await.expect("the checks are saved");
}

pub(crate) fn bucket(day: i64, policy_domain: &str, age: u32, data: &str) -> TlsReportBucket {
    TlsReportBucket {
        id: ids::new_id(),
        day,
        policy_domain: policy_domain.to_owned(),
        data_json: data.to_owned(),
        attempts: 0,
        created_at: START + age * SECOND,
    }
}

async fn add_buckets(store: &TestStore, buckets: &[TlsReportBucket]) {
    store.config.add_tls_report_buckets(buckets).await.expect("the buckets are saved");
}

async fn buckets_before(store: &TestStore, day: i64, max: usize) -> Vec<TlsReportBucket> {
    store.config.tls_report_buckets(day, max).await.expect("the buckets are readable")
}

fn windows() -> (i64, i64) {
    (START.unix_timestamp() / 3600, START.unix_timestamp() / 86_400)
}

pub(crate) fn counter(scope: CounterScope, window: CounterWindow, window_index: i64, count: i64) -> SendingCounter {
    let tenant_id = if scope == CounterScope::Tenant { TENANT_A } else { Uuid::nil() };
    let domain = if scope == CounterScope::SendingDomain { "example.com" } else { "" };
    SendingCounter { scope, tenant_id, domain: domain.to_owned(), window, window_index, count }
}

async fn add_counters(store: &TestStore, changes: &[SendingCounter], first_hour: i64, first_day: i64) {
    store.config.add_sending_counters(changes, first_hour, first_day).await.expect("the counters are saved");
}

async fn counts(store: &TestStore, first_hour: i64, first_day: i64) -> Vec<i64> {
    let counters = store.config.sending_counters(first_hour, first_day).await.expect("the counters are readable");
    counters.into_iter().map(|counter| counter.count).collect()
}

on_every_store! {
    async fn record_checks_are_replaced_as_a_set(store) {
        let (first, other) = (ids::new_id(), ids::new_id());
        assert!(checks_of(&store, first).await.is_empty());
        let dkim = check(&store, first, "TXT|egg202610._domainkey.example.com", "ok", Some("v=DKIM1; p=abc"));
        let cname = check(&store, first, "CNAME|bounce.example.com", "missing", None);
        let spf = check(&store, first, "TXT|example.com", "invalid", Some("v=spf1 -all"));
        replace_checks(&store, first, &[dkim.clone(), cname.clone(), spf.clone()]).await;
        replace_checks(&store, other, &[check(&store, other, "TXT|example.net", "ok", Some("x"))]).await;
        assert_eq!(checks_of(&store, first).await, [cname, dkim, spf]);

        store.clock.advance(10 * MINUTE);
        let newer = check(&store, first, "TXT|example.com", "ok", Some("v=spf1 include:egg -all"));
        replace_checks(&store, first, std::slice::from_ref(&newer)).await;
        assert_eq!(checks_of(&store, first).await, [newer]);
        assert_eq!(checks_of(&store, other).await.len(), 1);
        replace_checks(&store, first, &[]).await;
        assert!(checks_of(&store, first).await.is_empty());
    }

    async fn a_deleted_domain_takes_its_record_checks_with_it(store) {
        let domain = domain("example.com", TENANT_A);
        store.config.upsert_domain(&domain).await.expect("the domain is saved");
        replace_checks(&store, domain.id, &[check(&store, domain.id, "TXT|example.com", "ok", None)]).await;
        store.config.delete_domain(domain.id, false).await.expect("the domain is deleted");
        assert!(checks_of(&store, domain.id).await.is_empty());
    }

    async fn report_buckets_of_complete_days_are_listed_oldest_first(store) {
        let late = bucket(100, "b.example", 2, r#"{"n":1}"#);
        let second = bucket(100, "a.example", 3, r#"{"n":2}"#);
        let first = bucket(100, "a.example", 1, r#"{"n":3}"#);
        let earlier = bucket(99, "z.example", 0, "{}");
        let today = bucket(101, "a.example", 0, "{}");
        add_buckets(&store, &[late.clone(), second.clone(), today]).await;
        add_buckets(&store, &[first.clone(), earlier.clone()]).await;
        add_buckets(&store, &[]).await;
        assert_eq!(buckets_before(&store, 101, 100).await, [earlier.clone(), first.clone(), second, late]);
        assert_eq!(buckets_before(&store, 101, 2).await, [earlier, first]);
        assert!(buckets_before(&store, 99, 10).await.is_empty());
        assert_eq!(buckets_before(&store, 1000, 10).await.len(), 5);
    }

    async fn report_buckets_are_merged_in_one_step(store) {
        let first = bucket(100, "a.example", 0, r#"{"n":1}"#);
        let second = bucket(100, "a.example", 1, r#"{"n":2}"#);
        let kept = bucket(100, "b.example", 0, "{}");
        add_buckets(&store, &[first.clone(), second.clone(), kept.clone()]).await;
        let merged = TlsReportBucket { attempts: 1, ..bucket(100, "a.example", 5, r#"{"n":3}"#) };
        let replace = async |removed: &[Uuid], replacement: Option<&TlsReportBucket>| {
            let replaced = store.config.replace_tls_report_buckets(removed, replacement).await;
            replaced.expect("the buckets are replaced");
        };
        replace(&[first.id, second.id, ids::new_id()], Some(&merged)).await;
        assert_eq!(buckets_before(&store, 101, 10).await, [merged.clone(), kept.clone()]);
        replace(&[merged.id, kept.id], None).await;
        replace(&[], None).await;
        assert!(buckets_before(&store, 101, 10).await.is_empty());
    }

    async fn sending_counters_add_up_and_never_drop_below_zero(store) {
        let (hour, day) = windows();
        let global = |count| counter(CounterScope::Global, CounterWindow::Hour, hour, count);
        let tenant = |count| counter(CounterScope::Tenant, CounterWindow::Day, day, count);
        let sending_domain = |count| counter(CounterScope::SendingDomain, CounterWindow::Day, day, count);
        add_counters(&store, &[global(5), tenant(7), sending_domain(3)], hour - 1, day - 1).await;
        let second = [global(4), tenant(-2), sending_domain(1), sending_domain(1)];
        add_counters(&store, &second, hour - 1, day - 1).await;
        let counters = store.config.sending_counters(hour, day).await.expect("the counters are readable");
        assert_eq!(counters, [global(9), tenant(5), sending_domain(5)]);

        let of_other_tenant = SendingCounter { tenant_id: TENANT_B, ..tenant(-3) };
        add_counters(&store, &[tenant(-100), of_other_tenant], hour - 1, day - 1).await;
        assert_eq!(counts(&store, hour, day).await, [9, 0, 5]);
    }

    async fn old_sending_counters_are_not_read_and_the_next_write_prunes_them(store) {
        let (hour, day) = windows();
        let global = |window, index, count| counter(CounterScope::Global, window, index, count);
        let changes = [
            global(CounterWindow::Hour, hour - 3, 1),
            global(CounterWindow::Hour, hour - 1, 2),
            global(CounterWindow::Hour, hour, 3),
            global(CounterWindow::Day, day - 2, 4),
            global(CounterWindow::Day, day, 5),
        ];
        add_counters(&store, &changes, 0, 0).await;
        assert_eq!(counts(&store, hour, day).await, [3, 5]);
        assert_eq!(counts(&store, 0, 0).await, [1, 2, 3, 4, 5]);
        add_counters(&store, &[], hour - 1, day - 1).await;
        assert_eq!(counts(&store, 0, 0).await, [2, 3, 5]);
    }

    async fn a_newer_bucket_keeps_its_attempt_count(store) {
        let tried = TlsReportBucket { attempts: 4, ..bucket(7, "a.example", 0, "{}") };
        add_buckets(&store, std::slice::from_ref(&tried)).await;
        assert_eq!(only(buckets_before(&store, 8, 1).await), tried);
    }
}
