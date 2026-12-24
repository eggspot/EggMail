use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{SecretError, SecretProtector, SecretPurpose};
use eggmail_gateway::held_mail::HeldMail;
use eggmail_gateway::links::HandlingReport;
use eggmail_server::gateway::{Gateway, Settled};
use eggmail_smtp_protocol::Reply;
use eggmail_smtp_server::MailGate;
use eggmail_storage::records::{InboundActionKind, InboundActionState, InboundMessage, StoredBody};

use crate::gateway_rig::{GATEWAY_ON, Linked, gateway_on, handed_over, settled};
use crate::inbound_rig::{InboundRig, SENDER, SUPPORT, is_answered, mail, mail_of};
use crate::intake_rig::{say, send};
use crate::settings_rig::valid;
use crate::stores::{DAY, HOUR, MINUTE, SECOND, TestStore, only};

const LAPTOP: &str = "laptop@registered-only.example";
const SALES: &str = "sales@registered-only.example";
const A_WHILE: Duration = Duration::from_secs(30);

struct Rig {
    inbound: InboundRig,
    laptop: Linked,
}

struct LostKeys;

impl SecretProtector for LostKeys {
    fn protect(&self, _plaintext: &[u8], _purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        Err(SecretError::Damaged)
    }

    fn unprotect(&self, _protected: &[u8], _purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        Err(SecretError::Damaged)
    }
}

impl Rig {
    async fn start(store: TestStore) -> Self {
        Self::start_with(store, &[]).await
    }

    async fn start_with(store: TestStore, settings: &[(&'static str, &'static str)]) -> Self {
        let inbound = InboundRig::start_with_settings(store, &[&GATEWAY_ON[..], settings].concat()).await;
        let laptop = inbound.store.link_a_server(&inbound.acme, LAPTOP, true).await;
        inbound.refresh().await;
        Self { inbound, laptop }
    }

    fn gateway(&self) -> &Gateway {
        self.inbound.gateway()
    }

    async fn deliver(&self, recipient: &str) -> Reply {
        self.inbound.deliver(SENDER, recipient, &mail()).await
    }

    async fn deliver_to(&self, recipients: &[&str]) -> Reply {
        send(&mut self.inbound.connect().await, SENDER, recipients, &mail()).await
    }

    async fn fetched(&self) -> Option<HeldMail> {
        handed_over(self.gateway(), &self.laptop).await
    }

    async fn report(&self, message: &HeldMail, report: HandlingReport) -> Settled {
        settled(self.gateway(), &self.laptop, message, report).await
    }

    async fn held(&self) -> InboundMessage {
        self.inbound.received_by_acme().await
    }

    async fn knows(&self, writer: &str) -> bool {
        let known = self.inbound.store.config.is_gateway_correspondent(self.laptop.link.id, writer).await;
        known.expect("the writers are readable")
    }
}

on_both_stores! {
    async fn mail_for_a_linked_server_is_held_sealed_until_the_server_has_it(store) {
        let rig = Rig::start(store).await;
        rig.inbound.publish_spf("sender.test", true);
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        let held = rig.held().await;
        assert_eq!((held.action_kind, held.action_state), (InboundActionKind::Gateway, InboundActionState::Pending));
        assert_eq!((held.envelope_to.as_str(), held.subject.as_deref()), (LAPTOP, None));
        assert_eq!(held.route_id, Some(rig.laptop.link.id));
        let body = rig.inbound.store.inbound.raw(held.tenant_id, held.id).await.expect("the body is readable");
        let Some(StoredBody::Inline(sealed)) = body else {
            panic!("the body is not in the database: {body:?}");
        };
        assert!(sealed.starts_with(format!("{}:", SecretPurpose::HeldMail.name()).as_bytes()));

        let message = rig.fetched().await.expect("a message waits");
        let envelope = &message.envelope;
        assert_eq!((envelope.id, envelope.received_at), (held.id, rig.inbound.store.now()));
        assert_eq!((envelope.recipient.as_str(), envelope.sender.as_str()), (LAPTOP, SENDER));
        assert!(!envelope.is_spam);
        assert_eq!(envelope.verdict.as_ref().expect("a verdict")["spf"], "pass");
        let text = String::from_utf8(message.raw.to_vec()).expect("the message is UTF-8");
        assert!(text.starts_with("Return-Path: <bob@sender.test>\r\n") && text.contains("\r\nHi there."), "{text}");

        assert_eq!(rig.fetched().await.as_ref(), Some(&message), "it is handed out until the server has it");
        assert_eq!(rig.report(&message, HandlingReport::stored()).await, Settled::Taken);
        assert_eq!(rig.report(&message, HandlingReport::stored()).await, Settled::HandedOutAgain);
        assert_eq!(rig.fetched().await, None);
        let done = rig.held().await;
        assert_eq!((done.action_state, done.has_raw), (InboundActionState::Done, false));
    }

    async fn what_the_server_could_not_store_comes_again_later(store) {
        let rig = Rig::start(store).await;
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        for wait in [MINUTE, 5 * MINUTE, 15 * MINUTE, HOUR, HOUR] {
            let message = rig.fetched().await.expect("the message comes again");
            let report = HandlingReport::later("The mailbox is full.");
            assert_eq!(rig.report(&message, report).await, Settled::Taken);
            rig.inbound.store.pass(wait - SECOND);
            assert_eq!(rig.fetched().await, None, "{wait:?}");
            rig.inbound.store.pass(SECOND);
        }

        assert_eq!(rig.held().await.action_last_error.as_deref(), Some("The mailbox is full."));
        assert!(rig.fetched().await.is_some());
    }

    async fn a_waiting_server_gets_new_mail_at_once(store) {
        let rig = Rig::start(store).await;
        let waiting = rig.gateway().next_mail(&rig.laptop.link, A_WHILE);
        let (waiting, reply) = tokio::join!(waiting, rig.deliver(LAPTOP));
        assert_eq!(reply.code(), 250);
        let content = waiting.expect("the held mail is readable").expect("the message that just came");
        assert_eq!(HeldMail::parse(&content).expect("a held message").envelope.recipient, LAPTOP);
    }

    async fn every_address_gets_its_own_copy_and_a_tag_none(store) {
        let rig = Rig::start(store).await;
        let addresses = [LAPTOP.to_owned(), SALES.to_owned()];
        let (config, now) = (&rig.inbound.store.config, rig.inbound.store.now());
        let taken = config.replace_gateway_addresses(&rig.laptop.link, &addresses, now).await;
        assert!(taken.expect("the addresses are saved").is_empty());
        let recipients = [LAPTOP, "Laptop+shop@Registered-Only.example", SALES];
        assert_eq!(rig.deliver_to(&recipients).await.code(), 250);
        let mut received_for = Vec::new();
        while let Some(message) = rig.fetched().await {
            assert_eq!(rig.report(&message, HandlingReport::stored()).await, Settled::Taken);
            received_for.push(message.envelope.recipient);
        }

        received_for.sort();
        assert_eq!(received_for, addresses);
    }

    async fn an_unknown_address_of_the_domain_is_refused(store) {
        let rig = Rig::start(store).await;
        is_answered(&rig.deliver("desktop@registered-only.example").await, 550, "5.1.1");
        rig.inbound.store.end_link(&rig.laptop).await;
        rig.inbound.refresh().await;
        assert_eq!(rig.deliver(LAPTOP).await.code(), 550);
    }

    async fn a_server_that_stays_away_is_offline_until_it_is_back(store) {
        let rig = Rig::start(store).await;
        rig.inbound.store.pass(3 * DAY);
        rig.inbound.refresh().await;
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        rig.inbound.store.pass(SECOND);
        is_answered(&rig.deliver(LAPTOP).await, 451, "4.4.1");
        rig.gateway().note_connection(&rig.laptop.link).await.expect("the connection is noted");
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
    }

    async fn a_server_of_a_disabled_account_gets_nothing(store) {
        let rig = Rig::start(store).await;
        rig.inbound.store.disable_owner_of(&rig.laptop).await;
        is_answered(&rig.deliver(LAPTOP).await, 450, "4.2.1");
        let server = rig.gateway().sign_in(&rig.laptop.secret).await.expect("the links are readable");
        assert!(server.is_none());
    }

    async fn no_more_is_held_than_the_limit(store) {
        let rig = Rig::start_with(store, &[("Gateway:MaxHeldMegabytes", "1")]).await;
        assert_eq!(rig.inbound.deliver(SENDER, LAPTOP, &mail_of(700_000)).await.code(), 250);
        let announce = async || {
            let mut client = rig.inbound.connect().await;
            client.command("MAIL FROM:<bob@sender.test> SIZE=500000", 250).await;
            say(&mut client, &format!("RCPT TO:<{LAPTOP}>")).await
        };
        is_answered(&announce().await, 452, "4.2.2");
        let message = rig.fetched().await.expect("a message waits");
        assert_eq!(rig.report(&message, HandlingReport::stored()).await, Settled::Taken);
        assert_eq!(announce().await.code(), 250);
    }

    async fn a_linked_server_does_not_share_a_transaction_with_other_recipients(store) {
        let rig = Rig::start(store).await;
        for recipients in [[LAPTOP, SUPPORT], [SUPPORT, LAPTOP]] {
            is_answered(&rig.deliver_to(&recipients).await, 452, "4.5.3");
        }

        assert!(rig.inbound.has_received_nothing().await);
    }

    async fn only_a_proven_writer_is_remembered(store) {
        let rig = Rig::start(store).await;
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        assert!(!rig.knows(SENDER).await);
        rig.inbound.publish_spf("sender.test", true);
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        assert!(rig.knows(SENDER).await && !rig.knows("eve@sender.test").await);
    }

    async fn the_server_learns_what_is_spam(store) {
        let rig = Rig::start_with(store, &[("Inbound:Dnsbl:Zones:0", "bl.example")]).await;
        rig.inbound.dns.address("9.113.0.203.bl.example", "127.0.0.2");
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        let envelope = rig.fetched().await.expect("a message waits").envelope;
        assert!(envelope.is_spam);
        assert_eq!(envelope.verdict.expect("a verdict")["spamReason"], "blocklist");
    }

    async fn mail_that_cannot_be_read_does_not_hold_up_the_rest(store) {
        let rig = Rig::start(store).await;
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        let settings = valid(&GATEWAY_ON).gateway;
        let without_keys =
            gateway_on(&rig.inbound.store, &settings, Arc::new(LostKeys), MailGate::default(), Arc::new(|| {}));
        assert_eq!(handed_over(&without_keys, &rig.laptop).await, None);
        assert!(rig.inbound.store.logged().iter().any(|line| line.contains("cannot be read")));
        assert_eq!(rig.fetched().await, None);
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        let message = rig.fetched().await.expect("the next message");
        assert_eq!(rig.report(&message, HandlingReport::stored()).await, Settled::Taken);
        rig.inbound.store.pass(HOUR);
        assert_ne!(rig.fetched().await.expect("the first message").envelope.id, message.envelope.id);
    }

    async fn a_server_cannot_report_about_mail_of_another_one(store) {
        let rig = Rig::start(store).await;
        let phone = rig.inbound.store.link_a_server(&rig.inbound.acme, "phone@registered-only.example", true).await;
        assert_eq!(rig.deliver(LAPTOP).await.code(), 250);
        let message = rig.fetched().await.expect("a message waits");
        assert_eq!(handed_over(rig.gateway(), &phone).await, None);
        let answer = settled(rig.gateway(), &phone, &message, HandlingReport::stored()).await;
        assert_eq!(answer, Settled::Unknown);
        assert_eq!(only(rig.inbound.store.received(&rig.inbound.acme).await).action_state, InboundActionState::Pending);
    }
}
