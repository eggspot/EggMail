use eggmail_gateway::links::HandlingReport;
use eggmail_server::gateway::Settled;
use eggmail_storage::records::{ClaimedDelivery, InboundActionState, MessageSource};

use crate::gateway_rig::{GATEWAY_ON, Linked, handed_over, settled};
use crate::inbound_rig::{InboundRig, SENDER, mail};
use crate::stores::{DAY, HOUR, SECOND, TestStore, only};

const LAPTOP: &str = "laptop@registered-only.example";

struct Rig {
    inbound: InboundRig,
    laptop: Linked,
}

impl Rig {
    async fn holding_mail(store: TestStore, is_vouched_for: bool) -> Self {
        let inbound = InboundRig::start_with_settings(store, &GATEWAY_ON).await;
        let laptop = inbound.store.link_a_server(&inbound.acme, LAPTOP, false).await;
        inbound.refresh().await;
        inbound.publish_spf("sender.test", is_vouched_for);
        assert_eq!(inbound.deliver(SENDER, LAPTOP, &mail()).await.code(), 250);
        Self { inbound, laptop }
    }

    async fn upkeep(&self) -> usize {
        self.inbound.gateway().run_once().await.expect("the upkeep runs")
    }

    async fn returned(&self) -> Vec<ClaimedDelivery> {
        self.inbound.store.claim_deliveries().await
    }

    async fn is_returned_because(&self, explanation: &str) {
        let returned = only(self.returned().await);
        assert_eq!((returned.source, returned.recipient.as_str()), (MessageSource::Bounce, SENDER));
        assert!(returned.envelope_from.is_null());
        let text = self.inbound.store.queued_message(returned.message_id).await;
        assert!(text.contains(explanation) && text.contains(LAPTOP), "{text}");
        assert!(text.contains("Subject: Hello"), "{text}");
    }

    async fn is_given_up_because(&self, reason: &str) {
        let held = self.inbound.received_by_acme().await;
        assert_eq!((held.action_state, held.has_raw), (InboundActionState::Failed, false));
        assert_eq!(held.action_last_error.as_deref(), Some(reason));
    }
}

on_both_stores! {
    async fn mail_nobody_fetches_goes_back_after_a_month(store) {
        let rig = Rig::holding_mail(store, true).await;
        rig.inbound.store.pass(30 * DAY);
        assert_eq!(rig.upkeep().await, 0);
        rig.inbound.store.pass(SECOND);
        assert_eq!(rig.upkeep().await, 1);
        rig.is_returned_because("did not fetch the message in time").await;
        rig.is_given_up_because("expired").await;
        assert_eq!(rig.upkeep().await, 0);
        assert!(rig.returned().await.is_empty());
    }

    async fn mail_for_a_link_that_ended_goes_back_at_once(store) {
        let rig = Rig::holding_mail(store, true).await;
        rig.inbound.store.end_link(&rig.laptop).await;
        assert_eq!(rig.upkeep().await, 1);
        rig.is_returned_because("This address no longer exists").await;
        rig.is_given_up_because("link_ended").await;
    }

    async fn mail_the_server_refuses_goes_back_once(store) {
        let rig = Rig::holding_mail(store, true).await;
        let message = handed_over(rig.inbound.gateway(), &rig.laptop).await.expect("a message waits");
        for expected in [Settled::Taken, Settled::HandedOutAgain] {
            let report = HandlingReport::undeliverable("No mailbox has this address.");
            assert_eq!(settled(rig.inbound.gateway(), &rig.laptop, &message, report).await, expected);
        }

        rig.is_returned_because("refused the message").await;
        rig.is_given_up_because("No mailbox has this address.").await;
    }

    async fn nobody_is_told_about_mail_with_an_unproven_sender(store) {
        let rig = Rig::holding_mail(store, false).await;
        rig.inbound.store.end_link(&rig.laptop).await;
        assert_eq!(rig.upkeep().await, 1);
        rig.is_given_up_because("link_ended").await;
        assert!(rig.returned().await.is_empty());
        assert!(rig.inbound.store.logged().iter().any(|line| line.contains("nothing proves who sent it")));
    }

    async fn only_one_replica_returns_mail(store) {
        let rig = Rig::holding_mail(store, true).await;
        rig.inbound.store.end_link(&rig.laptop).await;
        assert!(rig.inbound.store.lease_is_free("gateway-upkeep").await);
        assert_eq!(rig.upkeep().await, 0);
        rig.inbound.store.pass(HOUR);
        assert_eq!(rig.upkeep().await, 1);
    }
}
