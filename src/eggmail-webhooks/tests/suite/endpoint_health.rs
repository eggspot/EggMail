use std::sync::Arc;

use eggmail_core::futures::join_all;
use eggmail_core::{BoxFuture, LogLevel};
use eggmail_storage::Storage;
use eggmail_storage::records::WebhookEndpoint;
use eggmail_testkit::{ManualClock, RecordedLog};
use eggmail_webhooks::EndpointHealth;

use crate::rig::{DAY, NOW, TENANT, endpoint_at, open_storage};

struct Watched {
    storage: Storage,
    endpoint: WebhookEndpoint,
    health: EndpointHealth,
    log: Arc<RecordedLog>,
}

impl Watched {
    async fn start() -> Self {
        let storage = open_storage(&Arc::new(ManualClock::starting_at(NOW))).await;
        let endpoint = endpoint_at(TENANT, "https://hooks.example.test/x");
        storage.config.upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
        let log = Arc::new(RecordedLog::default());
        let health = EndpointHealth::new(storage.config.clone(), storage.webhooks.clone(), 5 * DAY, log.clone());
        Self { storage, endpoint, health, log }
    }

    async fn stored(&self) -> WebhookEndpoint {
        let stored = self.storage.config.webhook_endpoint(self.endpoint.id).await;
        stored.expect("the endpoint is readable").expect("a known endpoint")
    }

    async fn events_told(&self) -> Vec<String> {
        let claimed = self.storage.webhooks.claim("test", 100, NOW + 30 * DAY, DAY).await.expect("readable");
        claimed.into_iter().map(|item| item.payload_json).collect()
    }

    async fn add_listener(&self) {
        let listener = endpoint_at(TENANT, "https://other.example.test/x");
        self.storage.config.upsert_webhook_endpoint(&listener).await.expect("the endpoint is saved");
    }
}

#[tokio::test]
async fn a_failure_starts_the_streak_and_a_success_ends_it() {
    let watched = Watched::start().await;
    watched.health.record_failure(&watched.endpoint, NOW).await.expect("recorded");
    watched.health.record_failure(&watched.endpoint, NOW + DAY).await.expect("recorded");
    let failing = watched.stored().await;
    assert_eq!(failing.failing_since, Some(NOW));
    watched.health.record_success(&failing).await.expect("recorded");
    assert_eq!(watched.stored().await.failing_since, None);
}

#[tokio::test]
async fn a_streak_longer_than_the_window_disables_the_endpoint_and_tells_the_tenant() {
    let watched = Watched::start().await;
    watched.add_listener().await;
    watched.health.record_failure(&watched.endpoint, NOW).await.expect("recorded");
    watched.health.record_failure(&watched.endpoint, NOW + 5 * DAY).await.expect("recorded");
    let stored = watched.stored().await;
    let reason = "Failing continuously since 2026-10-16T08:00:00.000Z";
    assert_eq!((stored.enabled, stored.disabled_reason.as_deref()), (false, Some(reason)));
    let told = watched.events_told().await;
    assert_eq!(told.len(), 1);
    assert!(told[0].contains(reason) && told[0].contains("webhook.endpoint.disabled"));
    assert_eq!(watched.log.at(LogLevel::Warning).len(), 1);
}

#[tokio::test]
async fn a_change_made_during_the_call_is_not_overwritten() {
    let watched = Watched::start().await;
    let changed = WebhookEndpoint {
        secret_protected: vec![9, 9, 9],
        url: "https://new.example.test/x".to_owned(),
        ..watched.endpoint.clone()
    };
    watched.storage.config.upsert_webhook_endpoint(&changed).await.expect("the endpoint is saved");
    watched.health.record_failure(&watched.endpoint, NOW).await.expect("recorded");
    assert_eq!(watched.stored().await, WebhookEndpoint { failing_since: Some(NOW), ..changed });
}

#[tokio::test]
async fn a_disabled_endpoint_does_not_start_a_streak() {
    let watched = Watched::start().await;
    let disabled = watched.storage.config.disable_webhook_endpoint(watched.endpoint.id, "off", NOW).await;
    assert!(disabled.expect("disabled"));
    watched.health.record_failure(&watched.endpoint, NOW).await.expect("recorded");
    let stored = watched.stored().await;
    assert_eq!((stored.enabled, stored.failing_since), (false, None));
}

#[tokio::test]
async fn an_unknown_endpoint_is_nothing_to_disable() {
    let watched = Watched::start().await;
    watched.health.disable(&endpoint_at(TENANT, "https://gone.example.test/"), "x", NOW).await.expect("ignored");
    assert!(watched.events_told().await.is_empty());
    assert!(watched.log.entries().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn calls_that_all_decide_at_once_to_disable_the_endpoint_tell_the_tenant_once() {
    let watched = Watched::start().await;
    watched.add_listener().await;
    let decisions = (0..32).map(|number| -> BoxFuture<'_, ()> {
        let watched = &watched;
        Box::pin(async move {
            let reason = format!("reason {number}");
            watched.health.disable(&watched.endpoint, &reason, NOW).await.expect("recorded");
        })
    });
    join_all(decisions).await;
    let told = watched.events_told().await;
    assert_eq!(told.len(), 1);
    let reason = watched.stored().await.disabled_reason.expect("a reason");
    assert!(told[0].contains(&format!("\"{reason}\"")));
}
