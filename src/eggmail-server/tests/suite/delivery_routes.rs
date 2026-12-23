use std::sync::Arc;

use eggmail_storage::records::{DashboardRole, MessageEventType};
use serde_json::json;

use crate::action_rig::eventually;
use crate::api_rig::Client;
use crate::runtime_rig::{RECIPIENT, ServerRig, World};

const RELAY_ROUTES: &str = "/api/v1/admin/relay-routes";
const TLS_POLICIES: &str = "/api/v1/admin/tls-policies";
const MESSAGES: usize = 3;

impl ServerRig {
    async fn administrator(&self) -> Client {
        self.add_user("root", DashboardRole::Admin, None).await;
        self.signed_in_to(Arc::clone(&self.runtime.api).router(), "root").await
    }

    fn refreshes(&self) -> u64 {
        self.runtime.outbound.delivery.config_refresh_count()
    }

    async fn until_refreshed_after(&self, earlier: u64) {
        eventually("delivery reads the changed routes", async || self.refreshes() > earlier).await;
    }

    async fn route_of_a_delivery(&self, subject: &str) -> String {
        let id = self.accept(subject, &[RECIPIENT]).await;
        self.settle().await;
        let attempts = self.attempts_of(id).await;
        let last = attempts.last().expect("an attempt");
        assert_eq!(last.event_type, MessageEventType::Delivered, "{last:?}");
        last.route.clone().expect("the route of the delivery")
    }

    async fn connections_for_messages(&self) -> usize {
        for number in 0..MESSAGES {
            self.accept(&format!("message {number}"), &[RECIPIENT]).await;
            self.settle().await;
        }

        assert_eq!(self.internet.remote.messages().len(), MESSAGES);
        self.internet.remote.connections()
    }
}

on_both_stores! {
    async fn a_relay_added_by_an_administrator_carries_the_next_message_until_it_is_deleted(store) {
        let rig = ServerRig::start(store).await;
        let admin = rig.administrator().await;
        assert_eq!(rig.route_of_a_delivery("before").await, "direct");

        let refreshes = rig.refreshes();
        let relay = json!({
            "name": "backup",
            "host": "mx.dest.example",
            "port": rig.internet.remote.mx_port(),
            "tlsMode": "none",
            "domains": ["dest.example"],
            "sendingDomains": ["example.org"],
        });
        let id = admin.post(RELAY_ROUTES, relay).await.is_created().id();
        rig.until_refreshed_after(refreshes).await;
        assert_eq!(rig.route_of_a_delivery("through the relay").await, "backup");

        let refreshes = rig.refreshes();
        admin.delete(&format!("{RELAY_ROUTES}/{id}")).await.has_no_content();
        rig.until_refreshed_after(refreshes).await;
        assert_eq!(rig.route_of_a_delivery("after").await, "direct");
        rig.shut_down().await;
    }

    async fn a_tls_policy_holds_mail_back_until_it_is_relaxed(store) {
        let rig = ServerRig::start(store).await;
        let admin = rig.administrator().await;
        let refreshes = rig.refreshes();
        let policy = json!({ "domainPattern": "dest.example", "level": "encrypt" });
        let id = admin.post(TLS_POLICIES, policy).await.is_created().id();
        rig.until_refreshed_after(refreshes).await;
        let held_back = rig.accept("only encrypted", &[RECIPIENT]).await;
        rig.settle().await;
        let attempts = rig.attempts_of(held_back).await;
        assert_eq!(attempts.last().expect("an attempt").event_type, MessageEventType::Deferred);
        assert!(rig.internet.remote.messages().is_empty());

        let refreshes = rig.refreshes();
        admin.patch(&format!("{TLS_POLICIES}/{id}"), json!({ "level": "may" })).await.is_ok();
        rig.until_refreshed_after(refreshes).await;
        rig.run_until_quiet().await;
        assert_eq!(rig.final_state_of(held_back).await, Some(MessageEventType::Delivered));
        assert_eq!(rig.route_of_a_delivery("in the clear").await, "direct");
        rig.shut_down().await;
    }
}

on_sqlite_store! {
    async fn a_connection_carries_no_more_messages_than_the_settings_allow(store) {
        let limits = [("Delivery:Throttle:MaxMessagesPerConnection", "1")];
        let rig = World::new(store).await.with_settings(&limits).start().await;
        assert_eq!(rig.connections_for_messages().await, MESSAGES);
        rig.shut_down().await;
    }

    async fn a_connection_is_used_again_for_the_next_message(store) {
        let rig = ServerRig::start(store).await;
        assert_eq!(rig.connections_for_messages().await, 1);
        rig.shut_down().await;
    }
}
