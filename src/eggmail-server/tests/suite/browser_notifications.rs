use std::sync::Arc;

use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::web_push::keys::{PushKeys, new_key};
use eggmail_storage::records::{MailFolderRole, MailboxPermission, PushSubscription};
use eggmail_testkit::{LoopbackHttp, http_response};
use serde_json::json;

use crate::action_rig::eventually;
use crate::api_mail::{LAN, MailRig, letter};
use crate::stores::{TestStore, only};

const PREFERENCES: &str = "/api/v1/mail/preferences";
const SUBSCRIBE: &str = "/api/v1/mail/notifications/subscribe";

struct Browser {
    rig: MailRig,
    service: LoopbackHttp,
    idle_holders: usize,
}

impl Browser {
    async fn new(store: TestStore, status: u16) -> Self {
        let rig = MailRig::new(store).await;
        let service = LoopbackHttp::answering(http_response(status, "")).await;
        let subscription = PushSubscription {
            id: ids::new_id(),
            user_id: rig.user("anna").await.id,
            endpoint: service.url("/push/of-anna"),
            client_key: public_key(),
            auth_secret: vec![9; 16],
            program: "Firefox".to_owned(),
            created_at: rig.now(),
        };
        rig.config.add_push_subscription(&subscription, 20).await.expect("the browser is saved");
        tokio::spawn(Arc::clone(&rig.server.push).run());
        let idle_holders = Arc::strong_count(&rig.server.push);
        Self { rig, service, idle_holders }
    }

    async fn receives(&self, subject: &str) {
        self.rig.arrives(&self.rig.mailbox, LAN, true, &letter(subject, "the words")).await;
    }

    async fn is_told(&self, times: usize) {
        eventually("the push service is called", async || self.service.call_count() >= times).await;
        assert_eq!(self.service.call_count(), times);
    }

    async fn is_done_looking(&self) {
        let push = &self.rig.server.push;
        eventually("every arrival is looked at", async || Arc::strong_count(push) <= self.idle_holders).await;
    }

    async fn browsers(&self) -> usize {
        let anna = self.rig.user("anna").await.id;
        self.rig.config.push_subscriptions(anna).await.expect("the browsers are readable").len()
    }
}

fn public_key() -> Vec<u8> {
    let key = new_key().expect("a key can be made");
    PushKeys::of_key(&key, "localhost").expect("the key is usable").public_key().to_vec()
}

on_both_stores! {
    async fn new_mail_is_announced_without_the_service_reading_along(store) {
        let browser = Browser::new(store, 201).await;
        browser.receives("A secret subject").await;
        browser.is_told(1).await;
        let call = only(browser.service.calls());
        assert!(call.request_line.starts_with("POST /push/of-anna "), "{}", call.request_line);
        assert_eq!(call.header("content-encoding"), Some("aes128gcm"));
        assert!(call.header("authorization").is_some_and(|value| value.starts_with("vapid t=")), "{call:?}");
        assert!(call.header("ttl").is_some());
        let content = String::from_utf8_lossy(&call.body);
        assert!(!content.contains("secret") && !content.contains(LAN), "the content is encrypted");
    }

    async fn a_browser_that_is_gone_is_forgotten(store) {
        let browser = Browser::new(store, 410).await;
        browser.receives("one").await;
        eventually("the browser is forgotten", async || browser.browsers().await == 0).await;
        browser.receives("two").await;
        assert_eq!(browser.service.call_count(), 1);
    }

    async fn only_wanted_mail_in_the_inbox_is_announced(store) {
        let browser = Browser::new(store, 201).await;
        let rig = &browser.rig;
        let blocked = json!({ "sender": LAN, "isTrusted": false });
        let blocked = rig.post("/senders", blocked).await.is_created().id();
        browser.receives("spam").await;
        assert_eq!(rig.mail(MailFolderRole::Spam).await.len(), 1);
        rig.anna.delete(&rig.path(&format!("/senders/{blocked}"))).await.has_no_content();
        browser.receives("wanted").await;
        browser.is_told(1).await;
        rig.anna.patch(PREFERENCES, json!({ "notifies": "nothing" })).await.is_ok();
        rig.anna.patch(PREFERENCES, json!({ "notifies": "inbox" })).await.is_ok();
        browser.receives("loud").await;
        browser.is_told(2).await;
        rig.anna.patch(PREFERENCES, json!({ "notifies": "nothing" })).await.is_ok();
        browser.receives("quiet").await;
        browser.is_done_looking().await;
        browser.is_told(2).await;
    }
}

on_sqlite_store! {
    async fn a_browser_registers_with_a_usable_key(store) {
        use base64::Engine as _;
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let rig = MailRig::new(store).await;
        let key = rig.anna.get("/api/v1/mail/notifications/key").await.is_ok();
        assert_eq!(URL_SAFE_NO_PAD.decode(key.string("publicKey")).expect("base64url").len(), 65);
        let wanted = |endpoint: &str, key: &[u8], secret: &[u8]| {
            json!({ "endpoint": endpoint, "p256dh": URL_SAFE_NO_PAD.encode(key), "auth": URL_SAFE_NO_PAD.encode(secret) })
        };
        let endpoint = "https://push.example/abc";
        let good = public_key();
        assert!(rig.anna.post(SUBSCRIBE, wanted(endpoint, &good, &[1; 16])).await.status.is_success());
        for unusable in [
            wanted("http://push.example/abc", &good, &[1; 16]),
            wanted(endpoint, &[4; 10], &[1; 16]),
            wanted(endpoint, &good, &[1; 3]),
        ] {
            rig.anna.post(SUBSCRIBE, unusable).await.is_problem(ErrorCode::ValidationFailed);
        }
        let anna = rig.user("anna").await.id;
        let saved = only(rig.config.push_subscriptions(anna).await.expect("the browsers are readable"));
        assert_eq!(saved.endpoint, endpoint);
        let reader = rig.member("reader", MailboxPermission::Read).await;
        let foreign = reader.post("/api/v1/mail/notifications/unsubscribe", json!({ "endpoint": endpoint })).await;
        assert!(!foreign.status.is_server_error());
        assert_eq!(rig.config.push_subscriptions(anna).await.expect("readable").len(), 1);
        rig.anna.post("/api/v1/mail/notifications/unsubscribe", json!({ "endpoint": endpoint })).await;
        assert!(rig.config.push_subscriptions(anna).await.expect("readable").is_empty());
    }
}
