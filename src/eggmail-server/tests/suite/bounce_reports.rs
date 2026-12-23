use std::sync::Arc;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_dsn::BounceTokens;
use eggmail_mime::MimeMessage;
use eggmail_server::bounces::processor::{attempt_window, retention_warning};
use eggmail_server::bounces::{BounceProcessor, ReportOutcome};
use eggmail_server::mailboxes::mail_content::{MailContent, Placement};
use eggmail_server::submission::{Submission, Submitter};
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{
    Domain, DomainStatus, MailDestination, MailFlags, MailFolderRole, MailMessageKind, Mailbox, MessageEventType,
    MessageQuery, NewMailMessage, SentMailState, Tenant,
};
use eggmail_webhooks::events;
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

use crate::intake_rig::{
    BOUNCE_DOMAIN, accepted, address, bounce_tokens, complaint, crlf, delivery_status, domain_of,
    forwarded_delivery_status, submission, submitter,
};
use crate::stores::{DAY, HOUR, MINUTE, START, TestStore, only};

const SENT: [MessageEventType; 2] = [MessageEventType::Queued, MessageEventType::Delivered];
const ISSUED_HOUR: OffsetDateTime = datetime!(2026-10-12 12:00 UTC);
const ORIGINAL: &str = "<orig@egg.test>";

struct Bounces {
    store: TestStore,
    acme: Tenant,
    globex: Tenant,
    example_org: Domain,
    example_net: Domain,
    tokens: BounceTokens,
    processor: BounceProcessor,
    submitter: Submitter,
}

struct SentMessage {
    id: Uuid,
    header: String,
}

impl Bounces {
    async fn with_history(store: TestStore) -> Self {
        let acme = store.add_tenant("Acme", store.now(), true).await;
        let globex = store.add_sending_tenant("Globex", "other.example").await;
        let created = store.now() - DAY;
        let example_org =
            Domain { id: ids::new_id_at(created), ..domain_of(&acme, "example.org", DomainStatus::Verified) };
        let example_net =
            Domain { id: ids::new_id_at(created - HOUR), ..domain_of(&acme, "example.net", DomainStatus::Verified) };
        store.save_domain(example_org.clone()).await;
        store.save_domain(example_net.clone()).await;
        store.add_webhook_for(&acme, &[events::BOUNCED, events::COMPLAINED]).await;
        let tokens = bounce_tokens();
        let clock = store.clock.clone();
        let processor =
            BounceProcessor::new(tokens.clone(), Arc::clone(&store.storage), clock, store.log.clone());
        let submitter = submitter(&store);
        Self { store, acme, globex, example_org, example_net, tokens, processor, submitter }
    }

    async fn without_history(store: TestStore) -> Self {
        Self::with_history(store.reopen_with(|options| options.history.mode = HistoryMode::StatsOnly).await).await
    }

    async fn queue(&self, tenant: &Tenant, domain: &str, recipient: &str, extra_fields: &str) -> SentMessage {
        let message =
            format!("From: Acme <news@{domain}>\nTo: {recipient}\nSubject: Hi\n{extra_fields}\nbody\n");
        let submission = Submission {
            message_id: None,
            envelope_from: address(&format!("news@{domain}")),
            ..submission(tenant, crlf(&message), &[recipient])
        };
        let id = accepted(self.submitter.submit(submission).await);
        let raw = self.store.queued_message(id).await;
        let parsed = MimeMessage::parse(raw.as_bytes());
        let header = parsed.headers().first_value_named("Message-ID").expect("a Message-ID").into_owned();
        SentMessage { id, header }
    }

    async fn send_from(&self, domain: &str, recipient: &str, attempted_at: OffsetDateTime) -> SentMessage {
        let message = self.queue(&self.acme, domain, recipient, "").await;
        self.store.deliver_everything(attempted_at).await;
        message
    }

    async fn send(&self, recipient: &str) -> SentMessage {
        self.send_from("example.org", recipient, self.store.now()).await
    }

    fn token(&self, domain: &Domain, issued_at: OffsetDateTime, destination: Option<&str>) -> String {
        self.tokens.local_part(self.acme.id, domain.id, issued_at, destination)
    }

    fn usual_token(&self) -> String {
        self.token(&self.example_org, self.store.now(), Some("dest.example"))
    }

    async fn process(&self, token: &str, report: &str) -> ReportOutcome {
        self.processor.process(token, report.as_bytes()).await.expect("the report is processed")
    }

    async fn report_bounce(&self, token: &str, recipient: &str, message_id: &str) {
        let report = delivery_status(&at_bounce_domain(token), recipient, Some(message_id));
        assert_eq!(self.process(token, &report).await, ReportOutcome::Bounce);
    }

    async fn report_complaint(&self, token: &str, recipient: &str, message_id: &str) {
        let report = complaint(&at_bounce_domain(token), recipient, message_id);
        assert_eq!(self.process(token, &report).await, ReportOutcome::Complaint);
    }

    async fn is_suppressed(&self, address: &str) -> bool {
        self.store.is_suppressed(&self.acme, address).await
    }

    async fn expect_nothing_changed(&self, victim: &str, message: &SentMessage) {
        assert!(!self.is_suppressed(victim).await, "{victim}");
        assert!(self.store.webhook_calls().await.is_empty(), "{victim}");
        assert_eq!(self.store.event_types(&self.acme, message.id).await, SENT, "{victim}");
    }
}

fn sent_copy_in(mailbox: &Mailbox, sent_at: OffsetDateTime) -> NewMailMessage {
    let placement = Placement {
        destination: MailDestination::Role(MailFolderRole::Sent),
        kind: MailMessageKind::Sent,
        flags: MailFlags::SEEN,
        received_at: sent_at,
    };
    let content = MailContent::read(crlf("From: anna@example.org\nSubject: Hi\n\nbody\n").into());
    content.for_mailbox(ids::new_id_at(sent_at), mailbox, placement)
}

fn at_bounce_domain(token: &str) -> String {
    format!("{token}@{BOUNCE_DOMAIN}")
}

on_both_stores! {
    async fn a_bounce_after_delivery_joins_the_history_of_its_message(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("gone@dest.example").await;
        assert_eq!(bounces.store.status_of(&bounces.acme, message.id).await, "delivered");
        bounces.report_bounce(&bounces.usual_token(), "Gone@Dest.Example", &message.header).await;

        let events = bounces.store.history.events(bounces.acme.id, message.id).await.expect("the history is readable");
        let types: Vec<_> = events.iter().map(|event| event.event_type).collect();
        assert_eq!(types, [SENT[0], SENT[1], MessageEventType::Bounced]);
        let bounce = &events[2];
        assert_eq!(bounce.recipient.as_deref(), Some("gone@dest.example"));
        assert_eq!((bounce.smtp_code, bounce.enhanced_code.as_deref()), (Some(550), Some("5.1.1")));
        assert!(bounce.message.as_deref().is_some_and(|text| text.contains("No such user")), "{bounce:?}");
        assert_eq!(bounces.store.status_of(&bounces.acme, message.id).await, "bounced");
        assert!(bounces.is_suppressed("gone@dest.example").await);
        let call = only(bounces.store.webhook_calls().await);
        assert_eq!(call.event_type, events::BOUNCED);
        assert!(call.payload_json.contains(&format!("\"message_id\":\"{}\"", ids::compact(message.id))));
        assert!(call.payload_json.contains("\"asynchronous\":true"), "{}", call.payload_json);
    }

    async fn a_bounce_after_delivery_reaches_the_mailbox_that_sent_the_message(store) {
        let bounces = Bounces::with_history(store).await;
        let anna = bounces.store.open_mailbox(&bounces.acme, "anna@example.org", &[]).await;
        let message = bounces.send("gone@dest.example").await;
        let copy = NewMailMessage {
            outbound_message_id: Some(message.id),
            ..sent_copy_in(&anna, bounces.store.now())
        };
        bounces.store.mail.ensure_mailbox(anna.tenant_id, anna.id, START).await.expect("the folders are created");
        bounces.store.mail.add(vec![copy]).await.expect("the copy is stored");
        bounces.report_bounce(&bounces.usual_token(), "gone@dest.example", &message.header).await;

        let outcome = only(bounces.store.queue.sent_mail_outcomes(10).await.expect("the outcomes are readable"));
        assert_eq!((outcome.message_id, outcome.tenant_id), (message.id, bounces.acme.id));
        assert_eq!((outcome.state, outcome.recipient.as_deref()), (SentMailState::Failed, Some("gone@dest.example")));
        assert_eq!((outcome.smtp_code, outcome.enhanced_code.as_deref()), (Some(550), Some("5.1.1")));
        assert_eq!(outcome.sender, "anna@example.org");
    }

    async fn a_message_id_chosen_by_the_client_is_found_in_any_case(store) {
        let bounces = Bounces::with_history(store).await;
        let fields = "Message-ID: <Mixed.Case.7@Example.ORG>\n";
        let message = bounces.queue(&bounces.acme, "example.org", "gone@dest.example", fields).await;
        assert_eq!(message.header, "<Mixed.Case.7@Example.ORG>");
        bounces.store.deliver_everything(bounces.store.now()).await;
        bounces.report_bounce(&bounces.usual_token(), "gone@dest.example", "<nobody@elsewhere.example>").await;
        assert!(bounces.store.webhook_calls().await.is_empty());
        bounces.report_bounce(&bounces.usual_token(), "gone@dest.example", "<mixed.case.7@example.org>").await;
        assert!(bounces.store.event_types(&bounces.acme, message.id).await.contains(&MessageEventType::Bounced));
        let call = only(bounces.store.webhook_calls().await);
        assert!(call.payload_json.contains(&ids::compact(message.id)), "{}", call.payload_json);
    }

    async fn a_complaint_joins_the_history_of_its_message(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("reader@dest.example").await;
        bounces.report_complaint(&bounces.usual_token(), "reader@dest.example", &message.header).await;
        let events = bounces.store.history.events(bounces.acme.id, message.id).await.expect("the history is readable");
        let complaint = events.iter().find(|event| event.event_type == MessageEventType::Complained);
        let complaint = complaint.expect("the complaint is recorded");
        assert_eq!(complaint.recipient.as_deref(), Some("reader@dest.example"));
        assert_eq!(complaint.message.as_deref(), Some("abuse"));
        assert_eq!(bounces.store.status_of(&bounces.acme, message.id).await, "complained");
        assert!(bounces.is_suppressed("reader@dest.example").await);
        assert_eq!(only(bounces.store.webhook_calls().await).event_type, events::COMPLAINED);
    }

    async fn the_token_of_another_tenant_attaches_nothing(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("gone@dest.example").await;
        let now = bounces.store.now();
        let foreign = bounces.tokens.local_part(bounces.globex.id, bounces.example_org.id, now, Some("dest.example"));
        bounces.report_bounce(&foreign, "gone@dest.example", &message.header).await;
        bounces.expect_nothing_changed("gone@dest.example", &message).await;
        assert!(bounces.store.event_types(&bounces.globex, message.id).await.is_empty());
        assert_eq!(bounces.store.status_of(&bounces.acme, message.id).await, "delivered");
    }

    async fn a_forged_report_about_a_neighbour_changes_nothing(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("attacker@dest.example").await;
        let token = bounces.usual_token();
        bounces.report_bounce(&token, "victim@dest.example", &message.header).await;
        bounces.report_complaint(&token, "victim@dest.example", &message.header).await;
        bounces.expect_nothing_changed("victim@dest.example", &message).await;
    }

    async fn a_token_of_another_hour_or_sending_domain_confirms_nothing(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("victim@dest.example").await;
        let now = bounces.store.now();
        let tokens = [
            bounces.token(&bounces.example_org, now - DAY, Some("dest.example")),
            bounces.token(&bounces.example_net, now, Some("dest.example")),
        ];
        for token in tokens {
            bounces.report_bounce(&token, "victim@dest.example", &message.header).await;
            bounces.report_complaint(&token, "victim@dest.example", &message.header).await;
            bounces.expect_nothing_changed("victim@dest.example", &message).await;
        }
    }

    async fn the_token_of_the_domain_that_sent_the_message_confirms_it(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send_from("example.net", "gone@dest.example", bounces.store.now()).await;
        let token = bounces.token(&bounces.example_net, bounces.store.now(), Some("dest.example"));
        bounces.report_bounce(&token, "gone@dest.example", &message.header).await;
        assert!(bounces.is_suppressed("gone@dest.example").await);
        assert!(bounces.store.event_types(&bounces.acme, message.id).await.contains(&MessageEventType::Bounced));
    }

    async fn a_message_nobody_tried_to_deliver_cannot_bounce(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.queue(&bounces.acme, "example.org", "gone@dest.example", "").await;
        bounces.report_bounce(&bounces.usual_token(), "gone@dest.example", &message.header).await;
        assert!(!bounces.is_suppressed("gone@dest.example").await);
        assert_eq!(bounces.store.event_types(&bounces.acme, message.id).await, [MessageEventType::Queued]);
    }

    async fn the_attempt_has_to_fall_into_the_window_of_the_token(store) {
        let bounces = Bounces::with_history(store).await;
        let window = attempt_window(ISSUED_HOUR);
        assert_eq!((window.from, window.until), (ISSUED_HOUR - 5 * MINUTE, ISSUED_HOUR + 2 * HOUR));
        let second = Duration::from_secs(1);
        let cases = [
            ("early@dest.example", window.from, true),
            ("too-early@dest.example", window.from - second, false),
            ("late@dest.example", window.until - second, true),
            ("too-late@dest.example", window.until, false),
        ];
        for (recipient, attempted_at, confirms) in cases {
            let message = bounces.send_from("example.org", recipient, attempted_at).await;
            bounces.report_bounce(&bounces.usual_token(), recipient, &message.header).await;
            assert_eq!(bounces.is_suppressed(recipient).await, confirms, "{recipient}");
        }
    }

    async fn a_report_without_a_known_message_id_changes_nothing(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("gone@dest.example").await;
        let token = bounces.usual_token();
        bounces.process(&token, &delivery_status(&at_bounce_domain(&token), "gone@dest.example", None)).await;
        bounces.report_bounce(&token, "gone@dest.example", "<never.sent@egg.test>").await;
        bounces.expect_nothing_changed("gone@dest.example", &message).await;
    }

    async fn a_forwarded_message_bounces_for_the_address_it_was_sent_to(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("alice@dest.example").await;
        let token = bounces.usual_token();
        let to = at_bounce_domain(&token);
        let report =
            forwarded_delivery_status(&to, "bob@dest.example", "alice@dest.example", Some(&message.header));
        bounces.process(&token, &report).await;
        assert!(bounces.is_suppressed("alice@dest.example").await);
        assert!(!bounces.is_suppressed("bob@dest.example").await);
        let events = bounces.store.history.events(bounces.acme.id, message.id).await.expect("the history is readable");
        let bounce = events.last().expect("the bounce is recorded");
        assert_eq!(bounce.recipient.as_deref(), Some("alice@dest.example"));
    }

    async fn a_token_without_a_destination_needs_no_confirmation(store) {
        let bounces = Bounces::with_history(store).await;
        let token = bounces.token(&bounces.example_org, bounces.store.now(), None);
        bounces.process(&token, &delivery_status(&at_bounce_domain(&token), "gone@dest.example", None)).await;
        assert!(bounces.is_suppressed("gone@dest.example").await);
    }

    async fn an_address_outside_the_destination_of_the_token_is_ignored(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("victim@customer.example").await;
        let token = bounces.usual_token();
        bounces.report_bounce(&token, "victim@customer.example", &message.header).await;
        bounces.report_complaint(&token, "victim@customer.example", &message.header).await;
        bounces.expect_nothing_changed("victim@customer.example", &message).await;
        let expected = "Information bounce: bounce ignored: it names an address outside the domain its bounce address \
            was issued for";
        assert!(bounces.store.logged().iter().any(|line| line == expected), "{:?}", bounces.store.logged());
    }

    async fn a_storage_failure_is_not_an_ignored_report(store) {
        let bounces = Bounces::with_history(store).await;
        let message = bounces.send("gone@dest.example").await;
        let token = bounces.usual_token();
        let report = delivery_status(&at_bounce_domain(&token), "gone@dest.example", Some(&message.header));
        bounces.store.storage.close().await;
        assert!(bounces.processor.process(&token, report.as_bytes()).await.is_err());
    }

    async fn only_a_genuine_token_of_a_known_tenant_counts(store) {
        let bounces = Bounces::with_history(store).await;
        let now = bounces.store.now();
        let forged =
            bounce_tokens().local_part(bounces.acme.id, bounces.example_org.id, now, Some("dest.example"));
        let of_nobody =
            bounces.tokens.local_part(ids::new_id(), bounces.example_org.id, now, Some("dest.example"));
        let expired = bounces.token(&bounces.example_org, now - 15 * DAY, None);
        for token in [forged, of_nobody, expired, "someone".to_owned()] {
            let report = delivery_status(&at_bounce_domain(&token), "gone@dest.example", None);
            assert_eq!(bounces.process(&token, &report).await, ReportOutcome::Ignored, "{token}");
        }

        let token = bounces.token(&bounces.example_org, now, None);
        assert_eq!(bounces.process(&token, "Subject: hi\r\n\r\nnot a report\r\n").await, ReportOutcome::Ignored);
        assert!(!bounces.is_suppressed("gone@dest.example").await);
    }

    async fn without_history_the_destination_of_the_token_decides(store) {
        let bounces = Bounces::without_history(store).await;
        let token = bounces.usual_token();
        let cases = [
            ("gone@dest.example", true),
            ("victim@customer.example", false),
        ];
        for (recipient, is_suppressed) in cases {
            bounces.report_bounce(&token, recipient, ORIGINAL).await;
            assert_eq!(bounces.is_suppressed(recipient).await, is_suppressed, "{recipient}");
            assert_eq!(bounces.store.webhook_calls().await.len(), usize::from(is_suppressed), "{recipient}");
        }

        bounces.report_complaint(&token, "reader@dest.example", ORIGINAL).await;
        bounces.report_complaint(&token, "reader@customer.example", ORIGINAL).await;
        assert!(bounces.is_suppressed("reader@dest.example").await);
        assert!(!bounces.is_suppressed("reader@customer.example").await);
    }

    async fn without_history_a_forwarded_report_needs_the_original_recipient(store) {
        let bounces = Bounces::without_history(store).await;
        let token = bounces.usual_token();
        let to = at_bounce_domain(&token);
        bounces.report_bounce(&token, "alice@mailbox.example", ORIGINAL).await;
        assert!(!bounces.is_suppressed("alice@mailbox.example").await);
        assert!(!bounces.is_suppressed("alice@dest.example").await);
        let named = forwarded_delivery_status(&to, "alice@mailbox.example", "alice@dest.example", Some(ORIGINAL));
        bounces.process(&token, &named).await;
        assert!(bounces.is_suppressed("alice@dest.example").await);
        assert!(!bounces.is_suppressed("alice@mailbox.example").await);
    }

    async fn an_international_destination_matches_in_both_of_its_forms(store) {
        let bounces = Bounces::without_history(store).await;
        let token = bounces.token(&bounces.example_org, bounces.store.now(), Some("Bücher.example"));
        bounces.report_bounce(&token, "Gone@XN--BCHER-KVA.EXAMPLE", ORIGINAL).await;
        assert!(bounces.is_suppressed("gone@xn--bcher-kva.example").await);
    }

    async fn without_history_a_report_leaves_no_record_of_the_message(store) {
        let bounces = Bounces::without_history(store).await;
        let message = bounces.send("gone@dest.example").await;
        bounces.report_bounce(&bounces.usual_token(), "gone@dest.example", &message.header).await;
        assert!(bounces.is_suppressed("gone@dest.example").await);
        let call = only(bounces.store.webhook_calls().await);
        assert!(call.payload_json.contains("\"message_id\":null"), "{}", call.payload_json);
        let history = &bounces.store.history;
        assert!(bounces.store.event_types(&bounces.acme, message.id).await.is_empty());
        assert!(history.message(bounces.acme.id, message.id).await.expect("the history is readable").is_none());
        assert!(history.search(&MessageQuery::default()).await.expect("the history is readable").items.is_empty());
    }
}

#[test]
fn a_history_shorter_than_the_life_of_a_bounce_address_gets_a_warning() {
    let cases = [
        (HistoryMode::Full, 7, 5, true),
        (HistoryMode::Full, 18, 5, true),
        (HistoryMode::Full, 19, 5, false),
        (HistoryMode::Full, 14, 0, false),
        (HistoryMode::Full, 0, 5, false),
        (HistoryMode::StatsOnly, 7, 5, false),
    ];
    for (mode, metadata_days, queue_days, warns) in cases {
        let warning = retention_warning(mode, metadata_days, DAY * queue_days);
        assert_eq!(warning.is_some(), warns, "{mode:?}, {metadata_days} days, {queue_days} days queued");
        if let Some(warning) = warning {
            assert!(warning.contains(&format!("Retention:MetadataDays ({metadata_days})")), "{warning}");
        }
    }
}
