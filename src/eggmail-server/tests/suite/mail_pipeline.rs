use eggmail_core::{SecretProtector as _, SecretPurpose, ids};
use eggmail_dkim::{DkimVerifier, SigningKey, VerifierOptions, dns_record};
use eggmail_storage::records::{DkimKey, MessageEventType, StatCounter};
use eggmail_testkit::{LoopbackHttp, PlainSecrets, http_response};
use eggmail_webhooks::{SigningSecret, sign};
use serde_json::{Value, json};

use crate::action_rig::eventually;
use crate::intake_rig::BOUNCE_DOMAIN;
use crate::runtime_rig::{RECIPIENT, SENDER, ServerRig, WEBHOOK_SECRET, World, no_such_user};
use crate::stores::{START, only};

impl World {
    pub(crate) async fn sign_as_example_org(&self) {
        let domain = only(self.config.domains(Some(self.acme.id)).await.expect("the domains are readable"));
        let key = SigningKey::generate().expect("a signing key");
        let encoded = key.to_der().expect("an encoded key");
        let public_key = key.public_key_base64().expect("a public key");
        self.internet.dns.txt(&dns_record::name(&domain.name, "egg1"), &dns_record::value(&public_key));
        let key = DkimKey {
            id: ids::new_id(),
            domain_id: domain.id,
            selector: "egg1".to_owned(),
            private_key_protected: PlainSecrets.protect(&encoded, SecretPurpose::DkimKey).expect("a protected key"),
            public_key_base64: public_key,
            created_at: START,
            active: true,
            retired_at: None,
        };
        self.config.add_dkim_key(&key).await.expect("the key is saved");
    }
}

on_both_stores! {
    async fn a_submitted_message_is_signed_delivered_recorded_and_counted(store) {
        let world = World::new(store).await;
        world.sign_as_example_org().await;
        let rig = world.start().await;
        let id = rig.submit("Autumn news", &[RECIPIENT]).await;
        rig.settle().await;
        let delivered = rig.internet.remote.only_message();
        let (name, host) = delivered.sender.split_once('@').expect("a bounce address");
        assert!(name.starts_with("b+") && host == BOUNCE_DOMAIN, "{}", delivered.sender);
        assert_eq!(delivered.recipients, [RECIPIENT]);
        let verifier = DkimVerifier::new(rig.internet.dns.clone(), rig.clock.clone(), VerifierOptions::default());
        let signature = only(verifier.verify(&delivered.body).await);
        assert!(signature.is_pass(), "{signature:?}");
        let text = delivered.text();
        assert!(text.contains("Subject: Autumn news\r\n") && text.contains("Received: from client.test"), "{text}");

        let last = only(rig.attempts_of(id).await);
        let expected = (MessageEventType::Delivered, Some(RECIPIENT), Some("direct"));
        assert_eq!((last.event_type, last.recipient.as_deref(), last.route.as_deref()), expected);
        assert_eq!(rig.status_of(&rig.acme, id).await, "delivered");
        assert_eq!(rig.count_of(StatCounter::Accepted).await, 1);
        assert_eq!(rig.count_of(StatCounter::Delivered).await, 1);
    }

    async fn a_refused_recipient_is_reported_to_the_sender_and_not_tried_again(store) {
        let rig = ServerRig::start(store).await;
        let gone = "gone@dest.example";
        rig.internet.remote.answer_recipients(move |recipient| (recipient == gone).then(no_such_user));
        rig.submit("first", &[gone]).await;
        rig.settle().await;
        let notice = only(rig.internet.notices());
        assert_eq!(notice.recipients, [SENDER]);
        assert!(notice.text().contains("Final-Recipient: rfc822; gone@dest.example"), "{}", notice.text());
        assert!(rig.is_suppressed(&rig.acme, gone).await);

        let connections = rig.internet.remote.connections();
        let again = rig.submit("second", &[gone]).await;
        rig.settle().await;
        assert_eq!(rig.final_state_of(again).await, Some(MessageEventType::Suppressed));
        assert_eq!(rig.internet.remote.connections(), connections);
    }

    async fn a_delivery_is_announced_with_a_signed_webhook(store) {
        let hook = LoopbackHttp::answering(http_response(200, "")).await;
        let rig = ServerRig::start(store).await;
        rig.call_for(&hook.url("/hook"), &["message.delivered"]).await;
        rig.submit("announced", &[RECIPIENT]).await;
        eventually("the webhook arrives", async || hook.call_count() == 1).await;
        let call = only(hook.calls());
        let header = |name| call.header(name).unwrap_or_else(|| panic!("no {name}"));
        let at = header("webhook-timestamp").parse().expect("unix seconds");
        let secret = SigningSecret::parse(WEBHOOK_SECRET).expect("a secret");
        assert_eq!(header("webhook-signature"), sign(header("webhook-id"), at, &call.body, &[secret]));
        assert_eq!(at, rig.now().unix_timestamp());
        let event: Value = serde_json::from_slice(&call.body).expect("the event is JSON");
        assert_eq!((&event["type"], &event["data"]["recipient"]), (&json!("message.delivered"), &json!(RECIPIENT)));
    }

    async fn the_server_keeps_no_state_per_message_or_destination_it_is_done_with(store) {
        let hook = LoopbackHttp::answering(http_response(200, "")).await;
        let world = World::new(store).await;
        let domains: Vec<_> = (0..25).map(|number| format!("busy{number}.example")).collect();
        for domain in &domains {
            world.internet.add_domain(domain);
        }

        let rig = world.start().await;
        rig.call_for(&hook.url("/hook"), &["message.delivered"]).await;
        let mut sizes = Vec::new();
        for round in 1..=4 {
            for domain in &domains {
                rig.submit(&format!("round {round}"), &[&format!("user@{domain}")]).await;
            }

            rig.settle().await;
            eventually("every delivery is announced", async || hook.call_count() == round * domains.len()).await;
            eventually("every session is over", async || rig.open_sessions() == 0).await;
            let outbound = &rig.runtime.outbound;
            sizes.push([
                outbound.throttle.tracked_destinations(),
                outbound.health.tracked_targets(),
                outbound.pool.idle_connections(),
                outbound.delivery.pending_groups(),
                rig.runtime.metrics.read().len(),
            ]);
        }

        assert!(sizes[1..].iter().all(|size| *size == sizes[1]), "{sizes:?}");
        assert_eq!(rig.internet.deliveries().len(), 4 * domains.len());
    }
}
