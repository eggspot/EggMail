use std::sync::Arc;

use eggmail_core::ids;
use eggmail_server::platform_events::PlatformEvents;
use eggmail_storage::records::{Domain, DomainStatus, Tenant, WebhookOutboxItem};
use eggmail_storage::stores::webhooks::PLATFORM_ENDPOINT_ID;
use eggmail_testkit::{LoopbackHttp, http_response};
use serde_json::{Value, json};

use crate::action_rig::eventually;
use crate::runtime_rig::{WEBHOOK_SECRET, World};
use crate::stores::{MINUTE, START, TestStore, only};

fn events_of(store: &TestStore, is_enabled: bool) -> PlatformEvents {
    PlatformEvents::new(&store.storage, Arc::clone(&store.clock) as _, Arc::clone(&store.log) as _, is_enabled)
}

async fn queued(store: &TestStore) -> Vec<WebhookOutboxItem> {
    store.webhooks.claim("test", 100, store.now(), MINUTE).await.expect("the outbox is readable")
}

async fn domain_of_a_customer(store: &TestStore) -> (Tenant, Domain) {
    let tenant = Tenant { external_id: Some("shop-7".to_owned()), ..store.add_tenant("Customer", START, true).await };
    store.config.upsert_tenant(&tenant).await.expect("the tenant is saved");
    let domain = store.add_domain(&tenant, "example.com", DomainStatus::Verified).await;
    (tenant, domain)
}

on_both_stores! {
    async fn a_new_status_of_a_domain_is_queued_for_the_platform(store) {
        let (tenant, domain) = domain_of_a_customer(&store).await;
        events_of(&store, true).domain_status_changed(&domain, DomainStatus::Verifying).await;
        let event = only(queued(&store).await);
        assert_eq!((event.endpoint_id, event.tenant_id), (PLATFORM_ENDPOINT_ID, tenant.id));
        assert_eq!(event.event_type, "domain.status.changed");
        let payload: Value = serde_json::from_str(&event.payload_json).expect("the payload is JSON");
        let expected = json!({
            "tenant_id": ids::compact(tenant.id),
            "tenant_external_id": "shop-7",
            "domain_id": ids::compact(domain.id),
            "domain": "example.com",
            "status": "verified",
            "previous_status": "verifying",
            "sending_paused": false,
        });
        assert_eq!(payload["data"], expected);
    }

    async fn nothing_is_queued_when_nobody_listens(store) {
        let (_, domain) = domain_of_a_customer(&store).await;
        events_of(&store, false).domain_status_changed(&domain, DomainStatus::Verifying).await;
        assert!(queued(&store).await.is_empty());
    }

    async fn the_server_delivers_events_to_the_configured_address(store) {
        let platform = LoopbackHttp::answering(http_response(200, "")).await;
        let url = platform.url("/mail-events");
        let settings = [("Platform:Events:Url", url.as_str()), ("Platform:Events:Secret", WEBHOOK_SECRET)];
        let rig = World::new(store).await.with_settings(&settings).start().await;
        let (_, domain) = domain_of_a_customer(&rig.world.store).await;
        events_of(&rig.world.store, true).domain_status_changed(&domain, DomainStatus::Verifying).await;
        eventually("the event arrives", async || platform.call_count() == 1).await;
        let call = only(platform.calls());
        assert!(call.request_line.starts_with("POST /mail-events "), "{}", call.request_line);
        assert!(call.header("webhook-signature").is_some_and(|signature| signature.starts_with("v1,")));
        rig.stop().await;
    }
}
