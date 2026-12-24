use eggmail_core::ids;
use eggmail_server::mailboxes::delivery::{ArrivedMail, MailboxDelivery};
use eggmail_server::mailboxes::mail_content::MailContent;
use eggmail_server::mailboxes::mail_writer::MailWriter;
use eggmail_server::mailboxes::received_verdict::{ReceivedVerdict, SpamReason};
use eggmail_server::platform_events::PlatformEvents;
use eggmail_storage::records::{
    DashboardRole, DashboardUser, InboundDmarcAction, MailFlags, MailFolderRole, MailMessage, MailMessageKind, Mailbox,
    MailboxMember, MailboxPermission, MailboxStatus, Tenant,
};
use serde_json::{Value, json};

use crate::inbound_rig::{InboundRig, InboundSetup, Mail, SENDER, SUPPORT, is_answered, mail, mail_from};
use crate::intake_rig::{say, send};
use crate::stores::{START, TestStore, only};

const DOMAIN_WITHOUT_ROUTES: &str = "registered-only.example";
const ANNA: &str = "anna@registered-only.example";

struct Rig {
    inbound: InboundRig,
    anna: Mailbox,
}

impl Rig {
    async fn start(store: TestStore) -> Self {
        Self::start_with(store, InboundSetup::default()).await
    }

    async fn start_with(store: TestStore, setup: InboundSetup) -> Self {
        let inbound = InboundRig::start_with(store, setup).await;
        let anna = inbound.store.open_mailbox(&inbound.acme, ANNA, &["sales@registered-only.example"]).await;
        inbound.refresh().await;
        Self { inbound, anna }
    }

    async fn another(&self, address: &str) -> Mailbox {
        let mailbox = self.inbound.store.open_mailbox(&self.inbound.acme, address, &[]).await;
        self.inbound.refresh().await;
        mailbox
    }

    async fn deliver_to(&self, recipients: &[&str]) -> u16 {
        send(&mut self.inbound.connect().await, SENDER, recipients, &mail()).await.code()
    }

    async fn inbox_of(&self, mailbox: &Mailbox) -> Vec<MailMessage> {
        self.inbound.store.mail_in(mailbox, MailFolderRole::Inbox).await
    }

    async fn spam_of(&self, mailbox: &Mailbox) -> Vec<MailMessage> {
        self.inbound.store.mail_in(mailbox, MailFolderRole::Spam).await
    }
}

fn verdict_of(message: &MailMessage) -> ReceivedVerdict {
    ReceivedVerdict::of_json(message.verdict_json.as_deref())
}

async fn reader_of(store: &TestStore, tenant: &Tenant, mailbox: &Mailbox) -> DashboardUser {
    let user = DashboardUser {
        id: ids::new_id(),
        user_name: "anna".to_owned(),
        password_hash: String::new(),
        role: DashboardRole::Member,
        tenant_id: Some(tenant.id),
        enabled: true,
        created_at: START,
        external_id: Some("person-7".to_owned()),
        display_name: None,
        scopes: None,
        has_second_factor: false,
    };
    store.config.upsert_dashboard_user(&user).await.expect("the user is saved");
    let member = MailboxMember {
        mailbox_id: mailbox.id,
        user_id: user.id,
        permission: MailboxPermission::Read,
        created_at: START,
    };
    store.config.set_mailbox_member(&member).await.expect("the member is saved");
    user
}

async fn platform_events_of(store: &TestStore) -> Vec<(String, Value)> {
    let items = store.webhook_calls().await.into_iter();
    let read = |json: &str| serde_json::from_str::<Value>(json).expect("the payload is JSON")["data"].clone();
    items.map(|item| (item.event_type.clone(), read(&item.payload_json))).collect()
}

on_both_stores! {
    async fn mail_for_a_mailbox_is_kept_in_its_inbox(store) {
        let rig = Rig::start(store).await;
        rig.inbound.publish_spf("sender.test", true);
        rig.inbound.publish_dmarc("sender.test", "reject");
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);

        let message = only(rig.inbox_of(&rig.anna).await);
        assert_eq!((message.kind, message.flags), (MailMessageKind::Received, MailFlags::NONE));
        assert_eq!((message.received_at, message.sent_at.is_some()), (rig.inbound.store.now(), true));
        assert_eq!((message.subject.as_deref(), &*message.snippet), (Some("Hello"), "Hi there."));
        assert_eq!((message.from_name.as_deref(), message.from_address.as_deref()), (Some("Bob"), Some(SENDER)));
        let verdict = verdict_of(&message);
        assert_eq!((&*verdict.spf, &*verdict.dkim, &*verdict.dmarc), ("pass", "none", "pass"));
        assert_eq!((verdict.spam_reason, verdict.spam_score), (None, None));
        let text = rig.inbound.store.mail_text(&message).await;
        assert!(text.starts_with("Return-Path: <bob@sender.test>\r\n"), "{text}");
        assert!(text.contains("\r\nReceived: ") && text.contains("\r\nAuthentication-Results: "), "{text}");
        assert!(rig.inbound.has_received_nothing().await);
    }

    async fn only_the_return_path_of_this_server_is_kept(store) {
        let rig = Rig::start(store).await;
        let forged = Mail { more_headers: "Return-Path: <someone@else.test>\r\n", ..Mail::default() }.text();
        assert_eq!(rig.inbound.deliver("", ANNA, &forged).await.code(), 250);
        let text = rig.inbound.store.mail_text(&only(rig.inbox_of(&rig.anna).await)).await;
        assert!(text.starts_with("Return-Path: <>\r\n") && !text.contains("someone@else.test"), "{text}");
    }

    async fn aliases_and_tags_reach_the_mailbox(store) {
        let rig = Rig::start(store).await;
        let vip = rig.another("anna+vip@registered-only.example").await;
        let reaching = [
            "ANNA@Registered-Only.Example",
            "anna+shop@registered-only.example",
            "sales@registered-only.example",
            "Sales+a+b@registered-only.example",
        ];
        for (count, address) in (1..).zip(reaching) {
            assert_eq!(rig.deliver_to(&[address]).await, 250, "{address}");
            assert_eq!(rig.inbox_of(&rig.anna).await.len(), count, "{address}");
        }

        assert_eq!(rig.deliver_to(&["anna+vip@registered-only.example"]).await, 250);
        assert_eq!((rig.inbox_of(&vip).await.len(), rig.inbox_of(&rig.anna).await.len()), (1, reaching.len()));
        for unknown in ["ann@registered-only.example", "+anna@registered-only.example"] {
            is_answered(&rig.inbound.deliver(SENDER, unknown, &mail()).await, 550, "5.1.1");
        }
    }

    async fn a_message_that_comes_twice_with_one_id_is_kept_once(store) {
        let rig = Rig::start(store).await;
        let store = &rig.inbound.store;
        let platform = PlatformEvents::new(&store.storage, store.clock.clone(), store.log.clone(), true);
        let writer = MailWriter::new(store.mail.clone(), None);
        let quotas = store.quotas(platform.clone());
        let delivery = MailboxDelivery::new(store.storage.clone(), writer, platform, store.log.clone(), quotas);
        let arrived = ArrivedMail {
            content: MailContent::read(mail().into()),
            received_at: store.now(),
            is_spam: false,
            verdict_json: None,
        };
        let message_id = ids::new_id_at(store.now());
        for _ in 0..2 {
            delivery.deliver_once(&arrived, &rig.anna, message_id).await.expect("the message is kept");
        }

        assert_eq!(only(rig.inbox_of(&rig.anna).await).id, message_id);
        assert_eq!(platform_events_of(store).await.len(), 1);
    }

    async fn one_message_gives_each_mailbox_one_copy(store) {
        let rig = Rig::start(store).await;
        let ben = rig.another("ben@registered-only.example").await;
        let recipients =
            [ANNA, "sales@registered-only.example", "anna+x@registered-only.example", "ben@registered-only.example"];
        assert_eq!(rig.deliver_to(&recipients).await, 250);
        assert_eq!((rig.inbox_of(&rig.anna).await.len(), rig.inbox_of(&ben).await.len()), (1, 1));
    }

    async fn a_mailbox_comes_before_the_routes_of_its_domain(store) {
        let rig = Rig::start(store).await;
        let support = rig.another(SUPPORT).await;
        assert_eq!(rig.deliver_to(&[SUPPORT]).await, 250);
        assert_eq!(rig.inbox_of(&support).await.len(), 1);
        assert!(rig.inbound.has_received_nothing().await);
        assert_eq!(rig.deliver_to(&["billing-7@example.org"]).await, 250);
        assert_eq!(rig.inbound.received_by_acme().await.envelope_to, "billing-7@example.org");
    }

    async fn a_mailbox_and_a_route_need_separate_transactions(store) {
        let rig = Rig::start(store).await;
        for (first, second) in [(ANNA, SUPPORT), (SUPPORT, ANNA)] {
            let mut client = rig.inbound.connect().await;
            client.begin_message(SENDER, &[first]).await;
            is_answered(&say(&mut client, &format!("RCPT TO:<{second}>")).await, 452, "4.5.3");
        }
    }

    async fn a_suspended_mailbox_takes_mail_later(store) {
        let rig = Rig::start(store).await;
        let store = &rig.inbound.store;
        store.change_mailbox(&rig.anna, |anna| anna.status = MailboxStatus::Suspended).await;
        is_answered(&rig.inbound.deliver(SENDER, ANNA, &mail()).await, 450, "4.2.1");
        store.change_mailbox(&rig.anna, |anna| anna.status = MailboxStatus::Active).await;
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
    }

    async fn the_address_of_a_deleted_mailbox_is_unknown_or_goes_to_a_route(store) {
        let rig = Rig::start(store).await;
        let support = rig.another(SUPPORT).await;
        for mailbox in [&rig.anna, &support] {
            let deleted = rig.inbound.store.config.delete_mailbox(mailbox.id, START).await;
            assert!(deleted.expect("the mailbox is deleted"));
        }

        is_answered(&rig.inbound.deliver(SENDER, ANNA, &mail()).await, 550, "5.1.1");
        assert_eq!(rig.deliver_to(&[SUPPORT]).await, 250);
        assert_eq!(rig.inbound.received_by_acme().await.envelope_to, SUPPORT);
    }

    async fn a_full_mailbox_takes_mail_later(store) {
        let rig = Rig::start(store).await;
        rig.inbound.store.change_mailbox(&rig.anna, |anna| anna.quota_bytes = Some(1000)).await;
        let mut client = rig.inbound.connect().await;
        for (size, code) in [(1001, 452), (1000, 250)] {
            client.command(&format!("MAIL FROM:<{SENDER}> SIZE={size}"), 250).await;
            client.command(&format!("RCPT TO:<{ANNA}>"), code).await;
            client.command("RSET", 250).await;
        }

        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        rig.inbound.store.change_mailbox(&rig.anna, |anna| anna.quota_bytes = Some(10)).await;
        is_answered(&rig.inbound.deliver(SENDER, ANNA, &mail()).await, 452, "4.2.2");
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);
    }

    async fn a_full_tenant_takes_mail_later_in_each_of_its_mailboxes(store) {
        let rig = Rig::start(store).await;
        rig.another("ben@registered-only.example").await;
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        let used = only(rig.inbox_of(&rig.anna).await).size;
        rig.inbound.store.limit_tenant(&rig.inbound.acme, used).await;
        for recipient in [ANNA, "ben@registered-only.example"] {
            is_answered(&rig.inbound.deliver(SENDER, recipient, &mail()).await, 452, "4.2.2");
        }

        rig.inbound.store.limit_tenant(&rig.inbound.acme, 2 * used).await;
        assert_eq!(rig.deliver_to(&["ben@registered-only.example"]).await, 250);
    }

    async fn mail_that_fails_dmarc_is_spam_unless_the_domain_refuses_it(store) {
        let rig = Rig::start(store).await;
        let support = rig.another(SUPPORT).await;
        rig.inbound.publish_spf("sender.test", false);
        rig.inbound.publish_dmarc("sender.test", "reject");
        for (count, action) in (1..).zip([InboundDmarcAction::RecordOnly, InboundDmarcAction::Flag]) {
            rig.inbound.act_on_dmarc(&rig.inbound.example_org, action).await;
            assert_eq!(rig.deliver_to(&[SUPPORT]).await, 250, "{action:?}");
            assert_eq!(rig.spam_of(&support).await.len(), count, "{action:?}");
        }

        let verdict = verdict_of(&rig.spam_of(&support).await[0]);
        assert_eq!((&*verdict.dmarc, verdict.spam_reason), ("fail", Some(SpamReason::Dmarc)));
        rig.inbound.act_on_dmarc(&rig.inbound.example_org, InboundDmarcAction::Reject).await;
        is_answered(&rig.inbound.deliver(SENDER, SUPPORT, &mail()).await, 550, "5.7.1");
        assert!(rig.inbox_of(&support).await.is_empty());
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        assert_eq!(rig.spam_of(&rig.anna).await.len(), 1);
    }

    async fn mail_without_a_usable_from_address_is_spam(store) {
        let rig = Rig::start(store).await;
        assert_eq!(rig.inbound.deliver(SENDER, ANNA, &mail_from("nobody at all")).await.code(), 250);
        let message = only(rig.spam_of(&rig.anna).await);
        assert_eq!(verdict_of(&message).spam_reason, Some(SpamReason::Dmarc));
    }

    async fn mail_from_a_listed_server_is_spam(store) {
        let settings = vec![("Inbound:Dnsbl:Zones:0", "bl.example")];
        let rig = Rig::start_with(store, InboundSetup { settings, ..InboundSetup::default() }).await;
        rig.inbound.dns.address("9.113.0.203.bl.example", "127.0.0.2");
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        let message = only(rig.spam_of(&rig.anna).await);
        assert_eq!(verdict_of(&message).spam_reason, Some(SpamReason::Blocklist));
        assert!(rig.inbox_of(&rig.anna).await.is_empty());
    }

    async fn the_platform_hears_about_new_mail_in_an_inbox(store) {
        let setup = InboundSetup { tells_the_platform: true, ..InboundSetup::default() };
        let rig = Rig::start_with(store, setup).await;
        let (store, acme) = (&rig.inbound.store, &rig.inbound.acme);
        let reader = reader_of(store, acme, &rig.anna).await;
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        let (event_type, data) = only(platform_events_of(store).await);
        assert_eq!(event_type, "mailbox.message.received");
        let expected = json!({
            "tenant_id": ids::compact(acme.id),
            "tenant_external_id": null,
            "mailbox_id": ids::compact(rig.anna.id),
            "mailbox_external_id": null,
            "address": ANNA,
            "message_id": ids::compact(only(rig.inbox_of(&rig.anna).await).id),
            "users": [{ "user_id": ids::compact(reader.id), "user_external_id": "person-7" }],
            "from_name": "Bob",
            "from_address": SENDER,
            "subject": "Hello",
            "snippet": "Hi there.",
            "unseen": 1,
        });
        assert_eq!(data, expected);
    }

    async fn the_platform_does_not_hear_about_spam(store) {
        let settings = vec![("Inbound:Dnsbl:Zones:0", "bl.example")];
        let setup = InboundSetup { settings, tells_the_platform: true, ..InboundSetup::default() };
        let rig = Rig::start_with(store, setup).await;
        rig.inbound.dns.address("9.113.0.203.bl.example", "127.0.0.2");
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        assert!(platform_events_of(&rig.inbound.store).await.is_empty());
    }

    async fn the_platform_is_warned_once_when_a_mailbox_is_nearly_full(store) {
        let setup = InboundSetup { tells_the_platform: true, ..InboundSetup::default() };
        let rig = Rig::start_with(store, setup).await;
        let store = &rig.inbound.store;
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        let size = only(rig.inbox_of(&rig.anna).await).size;
        let quota = 2 * size + size / 10;
        store.change_mailbox(&rig.anna, |anna| anna.quota_bytes = Some(quota)).await;
        platform_events_of(store).await;

        let mut warnings = Vec::new();
        for _ in 0..2 {
            assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
            warnings.extend(platform_events_of(store).await);
        }

        warnings.retain(|(event_type, _)| event_type == "mailbox.quota.warning");
        let (_, warning) = only(warnings);
        assert_eq!((&warning["address"], &warning["quota_bytes"]), (&json!(ANNA), &json!(quota)));
        assert!(warning["used_percent"].as_i64().is_some_and(|percent| (90..=100).contains(&percent)), "{warning}");
    }

    async fn the_platform_is_warned_once_when_a_tenant_is_nearly_full(store) {
        let setup = InboundSetup { tells_the_platform: true, ..InboundSetup::default() };
        let rig = Rig::start_with(store, setup).await;
        let store = &rig.inbound.store;
        let ben = "ben@registered-only.example";
        rig.another(ben).await;
        assert_eq!(rig.deliver_to(&[ANNA]).await, 250);
        let size = only(rig.inbox_of(&rig.anna).await).size;
        let quota = 3 * size + size / 10;
        store.limit_tenant(&rig.inbound.acme, quota).await;
        platform_events_of(store).await;

        let mut warnings = Vec::new();
        for recipients in [[ANNA, ben].as_slice(), &[ben]] {
            assert_eq!(rig.deliver_to(recipients).await, 250);
            warnings.extend(platform_events_of(store).await);
        }

        warnings.retain(|(event_type, _)| event_type.ends_with(".quota.warning"));
        let (event_type, warning) = only(warnings);
        assert_eq!((event_type.as_str(), &warning["quota_bytes"]), ("tenant.quota.warning", &json!(quota)));
        assert_eq!(warning["tenant_id"], ids::compact(rig.inbound.acme.id));
        assert!(warning["used_percent"].as_i64().is_some_and(|percent| (90..=100).contains(&percent)), "{warning}");
    }

    async fn a_domain_with_mailboxes_needs_no_routes(store) {
        let rig = Rig::start(store).await;
        for local_part in ["someone", "postmaster"] {
            let address = format!("{local_part}@{DOMAIN_WITHOUT_ROUTES}");
            is_answered(&rig.inbound.deliver(SENDER, &address, &mail()).await, 550, "5.1.1");
        }
    }
}
