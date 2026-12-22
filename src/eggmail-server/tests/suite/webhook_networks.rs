use std::sync::Arc;
use std::time::Duration;

use eggmail_core::IpNetwork;
use eggmail_server::webhook_networks::{SETTING_KEY, WebhookNetworks, parse};
use eggmail_storage::records::{Setting, Tenant};
use eggmail_webhooks::AllowedNetworks as _;

use crate::stores::{MINUTE, SECOND, START, TestStore};

const CACHE: Duration = Duration::from_secs(30);

fn networks(texts: &[&str]) -> Vec<IpNetwork> {
    texts.iter().map(|text| text.parse().expect("a network")).collect()
}

impl TestStore {
    async fn allow(&self, tenant: &Tenant, networks: &str) {
        let setting = Setting {
            key: SETTING_KEY.to_owned(),
            tenant_id: Some(tenant.id),
            value_json: serde_json::Value::from(networks).to_string(),
            updated_at: self.now(),
        };
        self.config.set_setting(&setting).await.expect("the setting is saved");
    }

    fn webhook_networks(&self) -> WebhookNetworks {
        WebhookNetworks::new(self.config.clone(), Arc::clone(&self.clock) as _)
    }
}

#[test]
fn networks_are_separated_by_commas_semicolons_spaces_or_lines() {
    let both = networks(&["10.0.0.0/8", "fd00::/8"]);
    for text in ["10.0.0.0/8,fd00::/8", "10.0.0.0/8, fd00::/8", " 10.0.0.0/8;fd00::/8 ", "10.0.0.0/8\nfd00::/8,"] {
        assert_eq!(parse(text), Ok(both.clone()), "{text:?}");
    }

    assert_eq!(parse(" , "), Ok(Vec::new()));
    let problem = parse("10.0.0.0/8, banana").expect_err("banana is not a network");
    assert!(problem.contains("banana") && !problem.contains("10.0.0.0"), "{problem}");
}

on_both_stores! {
    async fn a_tenant_has_no_allowed_networks_until_some_are_set(store) {
        let acme = store.add_tenant("Acme", START, true).await;
        let globex = store.add_tenant("Globex", START, true).await;
        let allowed = store.webhook_networks();
        assert!(allowed.of_tenant(acme.id).await.is_empty());

        store.allow(&acme, "10.0.0.0/8").await;
        assert!(allowed.of_tenant(acme.id).await.is_empty(), "the answer is kept for a while");
        store.pass(CACHE);
        assert_eq!(*allowed.of_tenant(acme.id).await, networks(&["10.0.0.0/8"]));
        assert!(allowed.of_tenant(globex.id).await.is_empty());
    }

    async fn a_change_on_this_server_is_seen_at_once(store) {
        let acme = store.add_tenant("Acme", START, true).await;
        let allowed = store.webhook_networks();
        assert!(allowed.of_tenant(acme.id).await.is_empty());
        store.allow(&acme, "10.0.0.0/8, fd00::/8").await;
        allowed.note_change();
        assert_eq!(*allowed.of_tenant(acme.id).await, networks(&["10.0.0.0/8", "fd00::/8"]));
        store.pass(CACHE - SECOND);
        store.allow(&acme, "").await;
        assert_eq!(allowed.of_tenant(acme.id).await.len(), 2);
        store.pass(SECOND);
        assert!(allowed.of_tenant(acme.id).await.is_empty());
    }

    async fn nothing_is_allowed_when_the_setting_cannot_be_read(store) {
        let acme = store.add_tenant("Acme", START, true).await;
        store.allow(&acme, "banana").await;
        let allowed = store.webhook_networks();
        assert!(allowed.of_tenant(acme.id).await.is_empty(), "a damaged value allows nothing");
        store.allow(&acme, "10.0.0.0/8").await;
        store.pass(MINUTE);
        store.close().await;
        assert!(allowed.load(acme.id).await.is_err());
        assert!(allowed.of_tenant(acme.id).await.is_empty());
    }
}
