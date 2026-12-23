use std::time::Duration;

use eggmail_auth::arc::{ArcValidator, ArcValidatorOptions};
use eggmail_core::ids;
use eggmail_dkim::{DkimVerifier, VerifierOptions};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{
    Domain, InboundActionKind, InboundActionState, InboundClaimLimits, InboundMessage, InboundRoute,
};
use eggmail_storage_portability::SwitchHost as _;

use crate::action_rig::{Receiver, catch_all, eventually};
use crate::inbound_rig::{SENDER, SUPPORT, dkim_signed, everything_stored, is_answered, mail, route};
use crate::intake_rig::{delivery_status, send};
use crate::mailbox_sending::header_of;
use crate::runtime_rig::{RECIPIENT, ServerRig, World};
use crate::smtp_attempts::ask;
use crate::stores::{HOUR, MINUTE, TestStore, only};

const LONG_ENOUGH_TO_GIVE_UP: Duration = Duration::from_millis(200);
const RECEIVING: [(&str, &str); 3] = [
    ("Inbound:Enabled", "true"),
    ("Inbound:MaxMessagesPerMinute", "1000000"),
    ("Inbound:MaxMessagesPerMinutePerRemote", "1000000"),
];

impl World {
    pub(crate) async fn receiving(store: TestStore) -> Self {
        let world = Self::new(store).await.with_settings(&RECEIVING);
        world.receive_at(&world.receiving_domain().await, |_| {}).await;
        world
    }

    async fn receiving_domain(&self) -> Domain {
        only(self.config.domains(Some(self.acme.id)).await.expect("the domains are readable"))
    }

    pub(crate) async fn storing_everything(self) -> Self {
        let domain = self.receiving_domain().await;
        self.add_route(route(&self.acme, &domain, everything_stored(10))).await;
        self
    }

    pub(crate) async fn calling(self, receiver: &Receiver) -> Self {
        let endpoint = self.call_for(&receiver.http.url("/inbound"), &["message.delivered"]).await;
        let to_webhook = catch_all(&self.acme, &self.receiving_domain().await, InboundActionKind::Webhook);
        self.add_route(InboundRoute { webhook_endpoint_id: Some(endpoint.id), ..to_webhook }).await;
        self
    }

    pub(crate) async fn only_received(&self) -> InboundMessage {
        only(self.received(&self.acme).await)
    }

    async fn state_of_the_action(&self) -> (InboundActionState, i64) {
        let message = self.only_received().await;
        (message.action_state, message.action_attempts)
    }
}

impl ServerRig {
    pub(crate) async fn receive(&self, sender: &str, recipient: &str, message: &str) -> Reply {
        send(&mut self.connect("bounce").await, sender, &[recipient], message).await
    }

    async fn until_the_action_is_done(&self) {
        let is_done = async || self.only_received().await.action_state == InboundActionState::Done;
        eventually("the action is done", is_done).await;
    }
}

on_both_stores! {
    async fn switching_receiving_off_keeps_bounces_working_and_actions_waiting(store) {
        let receiver = Receiver::start().await;
        let rig = World::receiving(store).await.calling(&receiver).await.start().await;
        rig.submit("bounced later", &[RECIPIENT]).await;
        rig.settle().await;
        let sent = rig.internet.remote.only_message();
        let message_id = header_of(&sent.text(), "Message-ID").expect("the message has an id");
        let bounce_address = sent.sender;
        rig.runtime.switch_control.pause_dispatch();
        assert_eq!(rig.receive(SENDER, SUPPORT, &mail()).await.code(), 250);

        let rig = rig.stop().await.with_settings(&[("Inbound:Enabled", "false")]).start().await;
        is_answered(&rig.receive(SENDER, SUPPORT, &mail()).await, 550, "5.1.1");
        let report = delivery_status(&bounce_address, RECIPIENT, Some(&message_id));
        assert_eq!(rig.receive("", &bounce_address, &report).await.code(), 250);
        eventually("the bounce is known", async || rig.is_suppressed(&rig.acme, RECIPIENT).await).await;
        let is_put_off = async || {
            rig.only_received().await.action_last_error.as_deref() == Some("inbound_disabled")
        };
        eventually("the action is put off", is_put_off).await;
        assert_eq!(rig.state_of_the_action().await, (InboundActionState::Pending, 1));
        let id_of_the_action = format!("evt_{}", ids::compact(rig.only_received().await.id));
        let calls_of_the_action = || receiver.webhook_ids().iter().filter(|id| **id == id_of_the_action).count();
        assert_eq!(calls_of_the_action(), 0);

        let rig = rig.stop().await.with_settings(&[("Inbound:Enabled", "true")]).start().await;
        rig.pass(HOUR);
        rig.until_the_action_is_done().await;
        assert_eq!(calls_of_the_action(), 1);
    }

    async fn an_action_cut_off_by_a_switch_is_given_back_and_repeated_with_the_same_id(store) {
        let receiver = Receiver::start().await;
        receiver.hold(1);
        let rig = World::receiving(store).await.calling(&receiver).await.start().await;
        assert_eq!(rig.receive(SENDER, SUPPORT, &mail()).await.code(), 250);
        receiver.until_called(1).await;
        rig.runtime.switch_control.pause_dispatch();
        rig.runtime.switch_control.finish_deliveries(LONG_ENOUGH_TO_GIVE_UP).await.expect("the action is given up");
        let given_back = (InboundActionState::Pending, 0);
        assert_eq!(rig.state_of_the_action().await, given_back);

        let limits = InboundClaimLimits::default();
        let claimed = rig.inbound.claim_actions("another", 10, rig.now(), MINUTE, &limits).await;
        assert_eq!(claimed.expect("the actions can be claimed").len(), 1);
        assert_eq!(rig.inbound.release_owned_leases("another").await.expect("the claim is given back"), 1);
        receiver.release();
        assert_eq!(rig.state_of_the_action().await, given_back);

        rig.runtime.switch_control.resume_dispatch();
        rig.until_the_action_is_done().await;
        assert_eq!(rig.state_of_the_action().await, (InboundActionState::Done, 1));
        let ids = receiver.webhook_ids();
        assert!(ids.len() == 2 && ids[0] == ids[1], "{ids:?}");
    }

    async fn mail_that_arrives_during_a_switch_is_asked_to_come_again(store) {
        let world = World::receiving(store).await.storing_everything().await.ready_to_switch();
        let rig = world.start().await;
        assert_eq!(rig.receive(SENDER, "before@example.org", &mail()).await.code(), 250);
        let mut halfway = rig.connect("bounce").await;
        halfway.begin_message(SENDER, &["halfway@example.org"]).await;

        rig.switch_away().await;
        let mut reply = ask(&mut halfway, "DATA").await.expect("an answer");
        if reply.is_intermediate() {
            reply = ask(&mut halfway, &format!("{}.", mail())).await.expect("an answer");
        }

        assert!(reply.is_transient_failure(), "{reply}");
        assert_eq!(rig.greeting("bounce").await, 421);
        assert_eq!(rig.only_received().await.envelope_to, "before@example.org");

        rig.call_the_switch_off().await;
        assert_eq!(rig.receive(SENDER, "halfway@example.org", &mail()).await.code(), 250);
        assert_eq!(rig.received(&rig.acme).await.len(), 2);
        rig.received_by(&rig.acme, "halfway@example.org").await;
    }

    async fn a_forwarded_message_arrives_signed_sealed_and_unchanged(store) {
        let world = World::receiving(store).await;
        world.sign_as_example_org().await;
        let to_us = catch_all(&world.acme, &world.receiving_domain().await, InboundActionKind::Forward);
        world.add_route(InboundRoute { forward_to: vec![RECIPIENT.to_owned()], ..to_us }).await;
        let original = dkim_signed(&mail(), "sender.test", "their1", &world.internet.dns, &world.store);
        let rig = world.start().await;
        assert_eq!(rig.receive(SENDER, SUPPORT, &original).await.code(), 250);
        rig.until_the_action_is_done().await;
        rig.settle().await;

        let copy = rig.internet.remote.only_message();
        let text = copy.text();
        assert!(copy.sender.starts_with("SRS0=") && copy.sender.ends_with("@example.org"), "{}", copy.sender);
        assert_eq!(copy.recipients, [RECIPIENT]);
        assert!(text.ends_with(&original), "{text}");
        assert_eq!(text.matches("X-EggMail-Hops: 1; ").count(), 1, "{text}");
        let verifier = DkimVerifier::new(rig.internet.dns.clone(), rig.clock.clone(), VerifierOptions::default());
        let signatures = verifier.verify(&copy.body).await;
        assert!(signatures.iter().all(|signature| signature.is_pass()), "{signatures:?}");
        let domains: Vec<_> = signatures.iter().filter_map(|signature| signature.domain.as_deref()).collect();
        assert_eq!(domains, ["example.org", "sender.test"]);
        let validator = ArcValidator::new(rig.internet.dns.clone(), ArcValidatorOptions::default());
        assert!(validator.validate(&copy.body).await.is_pass(), "{text}");

        let received = rig.only_received().await;
        assert!(!received.has_raw && received.forward_message_id.is_some(), "{received:?}");
    }
}
