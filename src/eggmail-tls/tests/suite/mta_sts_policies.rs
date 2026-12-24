use std::sync::Arc;
use std::time::Duration;

use eggmail_core::BoxFuture;
use eggmail_core::futures::join_all;
use eggmail_core::https::HttpsError;
use eggmail_dns::RecordType;
use eggmail_testkit::{ManualClock, ScriptedHttps, StaticDns, https_response};
use eggmail_tls::mta_sts::{MtaStsMode, MtaStsOptions, MtaStsSource, MxPattern};
use eggmail_tls::{MtaStsFetcher, MtaStsLookup, MtaStsPolicies, TlsFailure};

use crate::pki::NOW;

const DOMAIN: &str = "example.com";
const RECORD: &str = "_mta-sts.example.com";
const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86_400);

pub(crate) struct Rig {
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) dns: Arc<StaticDns>,
    pub(crate) https: Arc<ScriptedHttps>,
    pub(crate) policies: MtaStsPolicies,
}

pub(crate) fn body(mode: &str, mx: &str, max_age: Duration) -> String {
    format!("version: STSv1\nmode: {mode}\nmx: {mx}\nmax_age: {}\n", max_age.as_secs())
}

impl Rig {
    pub(crate) fn new() -> Self {
        Self::with_options(MtaStsOptions::default())
    }

    pub(crate) fn with_options(options: MtaStsOptions) -> Self {
        let clock = Arc::new(ManualClock::starting_at(NOW));
        let dns = Arc::new(StaticDns::default());
        let https = ScriptedHttps::answering(|_| Err(HttpsError::Connection));
        let fetcher = MtaStsFetcher::new(Arc::clone(&https) as _);
        let policies = MtaStsPolicies::new(Arc::clone(&dns) as _, fetcher, Arc::clone(&clock) as _, options);
        Self { clock, dns, https, policies }
    }

    pub(crate) fn publish(&self, id: &str) {
        self.dns.remove(RECORD).txt(RECORD, &format!("v=STSv1; id={id}"));
    }

    pub(crate) fn serve(&self, body: String) {
        self.https.answer_with(move |_| Ok(https_response(200, "text/plain", body.as_bytes())));
    }

    pub(crate) fn stop_serving(&self) {
        self.https.answer_with(|_| Ok(https_response(503, "text/plain", "")));
    }

    pub(crate) async fn find(&self) -> MtaStsLookup {
        self.policies.find(DOMAIN).await
    }

    async fn enforcing() -> Self {
        let rig = Self::new();
        rig.publish("v1");
        rig.serve(body("enforce", "mail.example.com", 7 * DAY));
        assert_eq!(rig.find().await.source, MtaStsSource::Fetched);
        rig
    }
}

pub(crate) fn mode_of(lookup: &MtaStsLookup) -> Option<MtaStsMode> {
    lookup.policy.as_ref().map(|policy| policy.mode)
}

pub(crate) fn mx_of(lookup: &MtaStsLookup) -> Vec<&str> {
    lookup.policy.iter().flat_map(|policy| &policy.mx_patterns).map(MxPattern::as_str).collect()
}

#[tokio::test]
async fn without_a_record_there_is_no_policy_and_no_request() {
    let rig = Rig::new();

    let found = rig.find().await;

    assert_eq!((found.source, found.policy.is_none()), (MtaStsSource::None, true));
    assert_eq!(rig.https.request_count(), 0);
}

#[tokio::test]
async fn a_policy_is_fetched_once_and_then_comes_from_the_cache() {
    let rig = Rig::new();
    rig.publish("v1");
    rig.serve(body("enforce", "mail.example.com", DAY));

    let first = rig.policies.find("EXAMPLE.com.").await;
    let second = rig.find().await;

    assert_eq!((first.source, second.source), (MtaStsSource::Fetched, MtaStsSource::Cache));
    assert_eq!(second.policy_id.as_deref(), Some("v1"));
    assert!(second.active_policy().is_some());
    assert_eq!((rig.https.request_count(), rig.policies.cached_policy_count()), (1, 1));
}

#[tokio::test]
async fn a_changed_id_brings_the_new_policy_at_once() {
    let rig = Rig::enforcing().await;
    rig.publish("v2");
    rig.serve(body("enforce", "new.example.com", DAY));

    let found = rig.find().await;

    assert_eq!((found.source, found.policy_id.as_deref()), (MtaStsSource::Fetched, Some("v2")));
    assert_eq!(mx_of(&found), ["new.example.com"]);
    assert_eq!(rig.https.request_count(), 2);
}

#[tokio::test]
async fn a_failed_fetch_keeps_the_cached_policy_and_tells_the_failure() {
    let rig = Rig::enforcing().await;
    rig.publish("v2");
    rig.stop_serving();

    let found = rig.find().await;

    assert_eq!((found.source, found.policy_id.as_deref()), (MtaStsSource::Cache, Some("v1")));
    assert_eq!(mode_of(&found), Some(MtaStsMode::Enforce));
    assert_eq!(found.failure, Some(TlsFailure::StsPolicyFetchError));
}

#[tokio::test]
async fn trouble_with_the_record_does_not_weaken_a_cached_policy() {
    let changes: [fn(&StaticDns); 4] = [
        |dns| {
            dns.remove(RECORD);
        },
        |dns| {
            dns.fail(RECORD, RecordType::TXT);
        },
        |dns| {
            dns.remove(RECORD).txt(RECORD, "v=STSv1; id=not valid!");
        },
        |dns| {
            dns.txt(RECORD, "v=STSv1; id=second");
        },
    ];
    for change in changes {
        let rig = Rig::enforcing().await;
        change(&rig.dns);
        rig.clock.advance(2 * HOUR);

        let found = rig.find().await;

        assert_eq!((found.source, mode_of(&found)), (MtaStsSource::Cache, Some(MtaStsMode::Enforce)));
        assert_eq!(rig.https.request_count(), 1);
    }
}

#[tokio::test]
async fn a_failure_without_a_cached_policy_is_told_for_the_reports() {
    let rig = Rig::new();
    rig.publish("v1");
    rig.https.answer_with(|_| Err(HttpsError::InvalidCertificate));

    let found = rig.find().await;

    assert_eq!((found.source, found.policy.is_none()), (MtaStsSource::None, true));
    assert_eq!(found.failure, Some(TlsFailure::StsWebpkiInvalid));
}

#[tokio::test]
async fn failed_fetches_wait_before_the_next_try() {
    let rig = Rig::new();
    rig.publish("v1");
    rig.stop_serving();
    rig.find().await;
    rig.find().await;
    assert_eq!(rig.https.request_count(), 1);

    rig.clock.advance(Duration::from_secs(6 * 60));
    rig.serve(body("enforce", "mail.example.com", DAY));

    assert_eq!(rig.find().await.source, MtaStsSource::Fetched);
    assert_eq!(rig.https.request_count(), 2);
}

#[tokio::test]
async fn an_unchanged_policy_is_checked_daily_and_lives_on_when_that_fails() {
    let rig = Rig::enforcing().await;
    rig.clock.advance(23 * HOUR);
    assert_eq!(rig.find().await.source, MtaStsSource::Cache);

    rig.clock.advance(2 * HOUR);
    assert_eq!(rig.find().await.source, MtaStsSource::Fetched);
    assert_eq!(rig.https.request_count(), 2);

    rig.clock.advance(25 * HOUR);
    rig.stop_serving();
    let found = rig.find().await;
    assert_eq!((found.source, found.failure), (MtaStsSource::Cache, Some(TlsFailure::StsPolicyFetchError)));
}

#[tokio::test]
async fn mode_none_replaces_an_enforced_policy_when_the_id_changes() {
    let rig = Rig::enforcing().await;
    rig.publish("v2");
    rig.serve("version: STSv1\nmode: none\nmax_age: 86400\n".to_owned());

    let found = rig.find().await;

    assert_eq!(mode_of(&found), Some(MtaStsMode::None));
    assert!(found.active_policy().is_none());
}

#[tokio::test]
async fn a_policy_without_an_age_is_used_once_and_forgets_the_cached_one() {
    let rig = Rig::enforcing().await;
    rig.publish("v2");
    rig.serve(body("enforce", "mail.example.com", Duration::ZERO));

    assert_eq!(rig.find().await.source, MtaStsSource::Fetched);
    assert_eq!(rig.policies.cached_policy_count(), 0);
}

#[tokio::test]
async fn an_invalid_domain_has_no_policy_and_asks_nothing() {
    let rig = Rig::new();

    assert_eq!(rig.policies.find("not a domain").await.source, MtaStsSource::None);
    assert_eq!(rig.dns.query_count(), 0);
}

#[tokio::test(start_paused = true)]
async fn simultaneous_lookups_share_one_request() {
    let rig = Rig::new();
    rig.publish("v1");
    rig.serve(body("enforce", "mail.example.com", DAY));
    rig.https.answer_after(Duration::from_secs(1));

    let found = join_all((0..10).map(|_| Box::pin(rig.find()) as BoxFuture<'_, MtaStsLookup>)).await;

    assert!(found.iter().all(|lookup| lookup.policy.is_some()));
    assert_eq!(rig.https.request_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_caller_that_gives_up_does_not_spoil_the_lookup_for_others() {
    let rig = Rig::new();
    rig.publish("v1");
    rig.serve(body("enforce", "mail.example.com", DAY));
    rig.https.answer_after(Duration::from_secs(10));

    let given_up = tokio::time::timeout(Duration::from_secs(1), rig.find()).await;
    let found = rig.find().await;

    assert!(given_up.is_err());
    assert!(found.policy.is_some());
    assert_eq!(rig.https.request_count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_lookup_that_takes_too_long_falls_back_to_the_cache() {
    let rig = Rig::with_options(MtaStsOptions { lookup_timeout: Duration::from_secs(5), ..MtaStsOptions::default() });
    rig.publish("v1");
    rig.serve(body("enforce", "mail.example.com", DAY));
    rig.find().await;
    rig.publish("v2");
    rig.https.never_answer();

    let found = rig.find().await;

    assert_eq!((found.source, found.policy_id.as_deref()), (MtaStsSource::Cache, Some("v1")));
    assert_eq!(found.detail.as_deref(), Some("lookup timed out"));
}

#[tokio::test]
async fn a_full_cache_drops_expired_policies_first_and_then_the_oldest() {
    let rig = Rig::with_options(MtaStsOptions { max_cached_policies: 3, ..MtaStsOptions::default() });
    for (domain, max_age) in [("a", HOUR), ("b", 7 * DAY), ("c", 7 * DAY), ("d", 7 * DAY)] {
        rig.dns.txt(&format!("_mta-sts.{domain}.example"), "v=STSv1; id=v1");
        rig.serve(body("enforce", "mail.example.com", max_age));
        assert_eq!(rig.policies.find(&format!("{domain}.example")).await.source, MtaStsSource::Fetched);
        rig.clock.advance(2 * HOUR);
    }

    assert_eq!(rig.policies.cached_policy_count(), 3);
    assert_eq!(rig.policies.find("b.example").await.source, MtaStsSource::Cache);

    rig.dns.txt("_mta-sts.e.example", "v=STSv1; id=v1");
    rig.policies.find("e.example").await;

    assert_eq!(rig.policies.cached_policy_count(), 3);
    assert_eq!(rig.policies.find("c.example").await.source, MtaStsSource::Cache);
    assert_eq!(rig.policies.find("b.example").await.source, MtaStsSource::Fetched);
}
