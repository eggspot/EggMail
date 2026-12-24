use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::message_trace::MessageTracer;
use eggmail_core::{EmailAddress, ids};
use eggmail_dsn::{BounceTokens, ForwardHopMarker, KeyRing};
use eggmail_policy::{SenderPolicy, SenderPolicyOptions};
use eggmail_server::change_signal::ChangeSignal;
use eggmail_server::ingest::{MailSubmission, Wake};
use eggmail_server::mailboxes::mail_writer::MailWriter;
use eggmail_server::mailboxes::sending::{MailboxSender, MailboxSenderServices};
use eggmail_server::platform_events::PlatformEvents;
use eggmail_server::security::app_passwords::AppPasswords;
use eggmail_server::submission::{Submission, SubmissionOptions, Submitter};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{
    ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, Domain, DomainStatus, IntakeResult, MessageContent,
    MessageEventType, MessageSource, RecordedContent, Tenant, WebhookEndpoint, WebhookOutboxItem,
};
use eggmail_testkit::RawSmtpClient;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::settings_rig::valid;
use crate::stores::{MINUTE, START, TestStore};

pub(crate) const BOUNCE_DOMAIN: &str = "bounces.egg.test";
pub(crate) const RECEIVED: &str = "Received: from client.test ([127.0.0.1])\r\n\tby egg.test with ESMTPSA id abc;\r\n\t\
    Mon, 12 Oct 2026 08:00:00 +0000\r\n";

pub(crate) struct Changes {
    pub(crate) domains: Arc<ChangeSignal>,
    pub(crate) content_settings: Arc<ChangeSignal>,
}

pub(crate) fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).unwrap_or_else(|error| panic!("{text}: {error}"))
}

pub(crate) fn crlf(text: &str) -> Vec<u8> {
    text.replace('\n', "\r\n").into_bytes()
}

pub(crate) fn sender_policy() -> SenderPolicy {
    SenderPolicy::new(SenderPolicyOptions::default()).expect("usable limits")
}

pub(crate) fn submission_options() -> SubmissionOptions {
    SubmissionOptions::new("egg.test", sender_policy())
}

pub(crate) fn submitter(store: &TestStore) -> Submitter {
    submitter_with(store, submission_options()).0
}

pub(crate) fn submitter_with(store: &TestStore, options: SubmissionOptions) -> (Submitter, Changes) {
    let changes = Changes { domains: Arc::default(), content_settings: Arc::default() };
    let submitter = Submitter::new(
        Arc::clone(&store.storage),
        store.clock.clone(),
        MessageTracer::disabled(),
        Arc::clone(&changes.domains),
        Arc::clone(&changes.content_settings),
        options,
    );
    (submitter, changes)
}

pub(crate) fn mail_submission(store: &TestStore, submitter: Arc<Submitter>, wake_delivery: Wake) -> MailSubmission {
    let platform = PlatformEvents::new(&store.storage, store.clock.clone(), store.log.clone(), false);
    let sender = MailboxSender::new(MailboxSenderServices {
        storage: Arc::clone(&store.storage),
        writer: MailWriter::new(store.mail.clone(), None),
        submitter,
        protection: store.protection(None, &Arc::default()),
        quotas: store.quotas(platform),
        clock: store.clock.clone(),
        log: store.log.clone(),
        daily_send_limit: valid(&[]).mail.daily_send_limit,
        wake_delivery,
    });
    MailSubmission {
        app_passwords: AppPasswords::new(store.config.clone(), store.clock.clone()),
        sender: Arc::new(sender),
    }
}

pub(crate) fn submission<'a>(
    tenant: &'a Tenant,
    message: impl Into<Vec<u8>>,
    recipients: &[impl AsRef<str>],
) -> Submission<'a> {
    Submission {
        message_id: None,
        tenant,
        source: MessageSource::Smtp,
        envelope_from: address("bounce@example.org"),
        recipients: recipients.iter().map(|recipient| address(recipient.as_ref())).collect(),
        message: Bytes::from(message.into()),
        received_header: RECEIVED.as_bytes(),
        remote_address: None,
        authenticated: None,
        idempotency: None,
        store_attachments: None,
        tags: Vec::new(),
    }
}

pub(crate) fn accepted(result: Result<IntakeResult, impl std::fmt::Debug>) -> Uuid {
    let result = result.unwrap_or_else(|error| panic!("the message is accepted: {error:?}"));
    assert!(result.is_accepted(), "{result:?}");
    result.message_id()
}

pub(crate) fn domain_of(tenant: &Tenant, name: &str, status: DomainStatus) -> Domain {
    Domain {
        id: ids::new_id(),
        tenant_id: tenant.id,
        name: name.to_owned(),
        status,
        return_path_host: None,
        return_path_verified: false,
        created_at: START,
        last_checked_at: Some(START),
        next_check_at: Some(START),
        consecutive_failures: 0,
        temporary_failure_since: None,
        sending_paused: false,
        last_error: None,
    }
}

pub(crate) fn key_ring() -> Arc<KeyRing> {
    Arc::new(KeyRing::new(&[(1, KeyRing::generate_key())], 1).expect("a usable key"))
}

pub(crate) fn bounce_tokens() -> BounceTokens {
    BounceTokens::new(key_ring())
}

pub(crate) fn hop_marker() -> ForwardHopMarker {
    ForwardHopMarker::new(key_ring())
}

pub(crate) fn delivery_status(to: &str, final_recipient: &str, message_id: Option<&str>) -> String {
    delivery_status_of(to, &format!("Final-Recipient: rfc822; {final_recipient}\r\n"), message_id)
}

pub(crate) fn forwarded_delivery_status(
    to: &str,
    final_recipient: &str,
    original_recipient: &str,
    message_id: Option<&str>,
) -> String {
    let fields =
        format!("Final-Recipient: rfc822; {final_recipient}\r\nOriginal-Recipient: rfc822;{original_recipient}\r\n");
    delivery_status_of(to, &fields, message_id)
}

fn delivery_status_of(to: &str, recipient_fields: &str, message_id: Option<&str>) -> String {
    let returned = message_id.map_or_else(String::new, |id| {
        format!("--BB\r\nContent-Type: text/rfc822-headers\r\n\r\nMessage-ID: {id}\r\nSubject: Hi\r\n\r\n")
    });
    format!(
        "From: MAILER-DAEMON@remote.example\r\nTo: {to}\r\nSubject: Undelivered Mail Returned to Sender\r\n\
         Auto-Submitted: auto-replied\r\n\
         Content-Type: multipart/report; report-type=delivery-status; boundary=\"BB\"\r\n\r\n\
         --BB\r\nContent-Type: text/plain\r\n\r\nCould not deliver.\r\n\
         --BB\r\nContent-Type: message/delivery-status\r\n\r\nReporting-MTA: dns; remote.example\r\n\r\n\
         {recipient_fields}Action: failed\r\nStatus: 5.1.1\r\nDiagnostic-Code: smtp; 550 5.1.1 No such user\r\n\r\n\
         {returned}--BB--\r\n"
    )
}

pub(crate) fn complaint(to: &str, recipient: &str, message_id: &str) -> String {
    format!(
        "From: fbl@isp.example\r\nTo: {to}\r\nSubject: FW: spam\r\n\
         Content-Type: multipart/report; report-type=feedback-report; boundary=\"FF\"\r\n\r\n\
         --FF\r\nContent-Type: text/plain\r\n\r\nAbuse report.\r\n\
         --FF\r\nContent-Type: message/feedback-report\r\n\r\nFeedback-Type: abuse\r\nUser-Agent: SomeISP/1.0\r\n\
         Version: 1\r\nOriginal-Rcpt-To: <{recipient}>\r\n\r\n\
         --FF\r\nContent-Type: message/rfc822\r\n\r\nFrom: news@example.org\r\nMessage-ID: {message_id}\r\n\
         Subject: Offer\r\n\r\nbody\r\n--FF--\r\n"
    )
}

pub(crate) async fn say(client: &mut RawSmtpClient, line: &str) -> Reply {
    client.send(&format!("{line}\r\n")).await;
    client.read_reply().await.expect("a reply")
}

pub(crate) async fn send(client: &mut RawSmtpClient, sender: &str, recipients: &[&str], message: &str) -> Reply {
    let reply = say(client, &format!("MAIL FROM:<{sender}>")).await;
    if reply.code() != 250 {
        return reply;
    }

    for recipient in recipients {
        let reply = say(client, &format!("RCPT TO:<{recipient}>")).await;
        if reply.code() != 250 {
            client.command("RSET", 250).await;
            return reply;
        }
    }

    client.command("DATA", 354).await;
    say(client, &format!("{message}.")).await
}

impl TestStore {
    pub(crate) async fn add_domain(&self, tenant: &Tenant, name: &str, status: DomainStatus) -> Domain {
        self.save_domain(domain_of(tenant, name, status)).await
    }

    pub(crate) async fn save_domain(&self, domain: Domain) -> Domain {
        self.config.upsert_domain(&domain).await.expect("the domain is saved");
        domain
    }

    pub(crate) async fn add_sending_tenant(&self, name: &str, domain: &str) -> Tenant {
        let tenant = self.add_tenant(name, START, true).await;
        self.add_domain(&tenant, domain, DomainStatus::Verified).await;
        tenant
    }

    pub(crate) async fn add_webhook_for(&self, tenant: &Tenant, event_types: &[&str]) -> WebhookEndpoint {
        let endpoint = WebhookEndpoint {
            id: ids::new_id(),
            tenant_id: tenant.id,
            url: "https://hooks.example/x".to_owned(),
            secret_protected: vec![1, 2, 3],
            event_types: event_types.iter().map(|name| (*name).to_owned()).collect(),
            enabled: true,
            disabled_reason: None,
            disabled_at: None,
            created_at: START,
            failing_since: None,
        };
        self.config.upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
        endpoint
    }

    pub(crate) async fn webhook_calls(&self) -> Vec<WebhookOutboxItem> {
        self.webhooks.claim("test", 100, self.now(), MINUTE).await.expect("the outbox is readable")
    }

    pub(crate) async fn is_suppressed(&self, tenant: &Tenant, address: &str) -> bool {
        self.config.is_suppressed(tenant.id, address).await.expect("the suppression list is readable")
    }

    pub(crate) async fn claim_deliveries(&self) -> Vec<ClaimedDelivery> {
        self.queue.claim("test", 1000, self.now(), MINUTE).await.expect("the queue is readable")
    }

    pub(crate) async fn queued_message(&self, message_id: Uuid) -> String {
        let raw = self.queue.raw(message_id).await.expect("the queue is readable").expect("the message is queued");
        String::from_utf8(raw.to_vec()).expect("the message is UTF-8")
    }

    pub(crate) async fn deliver_everything(&self, at: OffsetDateTime) {
        for delivery in self.claim_deliveries().await {
            let attempt = DeliveryAttempt {
                smtp_code: Some(250),
                ..DeliveryAttempt::new(delivery.delivery_id, DeliveryOutcome::Delivered, at)
            };
            self.queue.record_attempt(attempt).await.expect("the attempt is recorded");
        }
    }

    pub(crate) async fn recorded_content(&self, tenant: &Tenant, message_id: Uuid) -> MessageContent {
        let detail = self.history.message(tenant.id, message_id).await.expect("the history is readable");
        match detail.expect("the message is in the history").content {
            RecordedContent::Available(content) => content,
            other => panic!("no content: {other:?}"),
        }
    }

    pub(crate) async fn status_of(&self, tenant: &Tenant, message_id: Uuid) -> String {
        let detail = self.history.message(tenant.id, message_id).await.expect("the history is readable");
        detail.expect("the message is in the history").summary.status
    }

    pub(crate) async fn event_types(&self, tenant: &Tenant, message_id: Uuid) -> Vec<MessageEventType> {
        let events = self.history.events(tenant.id, message_id).await.expect("the history is readable");
        events.into_iter().map(|event| event.event_type).collect()
    }

    pub(crate) fn pass(&self, time: Duration) {
        self.clock.advance(time);
    }
}
