use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{EmailAddress, SecretPurpose, ids};
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, AcmeAccount, CounterScope, CounterWindow, DeliveryAttempt, DeliveryOutcome,
    DkimKey, Domain, DomainRecordCheck, DomainStatus, IdempotencyKey, InboundActionKind, InboundActionOutcome,
    InboundActionProgress, InboundAuthResults, InboundClaimLimits, InboundDmarcDisposition, InboundDomainSettings,
    InboundMatchKind, InboundMessageDraft, InboundRoute, InboundWebhookFormat, IntakeResult, MailDestination,
    MailDuplicateRule, MailFlags, MailFolderRole, MailMessageKind, Mailbox, MailboxStatus, MessageContent,
    MessageSource, NewMailMessage, ObjectEncryptionKey, RelayRoute, SendingCounter, Setting, StatCounter, StatKey,
    StoredCertificate, Suppression, SuppressionReason, Tenant, TlsReportBucket, VerpKey, WebhookEndpoint,
    WebhookEventDraft,
};
use eggmail_storage::rules::search_terms;
use eggmail_testkit::Random;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::rig::{DAY, MINUTE, START, Store};

pub(crate) const TENANT: Uuid = Uuid::from_u128(0x0a00_0000_0000_4000_8000_0000_0000_000a);
pub(crate) const IDEMPOTENCY_KEY: &str = "order-17";
pub(crate) const HISTORY_DAYS: u32 = 5;
pub(crate) const MESSAGES_PER_DAY: usize = 3;
pub(crate) const QUEUED_MESSAGES: usize = 3;
pub(crate) const QUEUED_DELIVERIES: usize = 2 * QUEUED_MESSAGES;
pub(crate) const LARGE_BODY: usize = 100_000;
pub(crate) const SECRETS: [&str; 7] = [
    "dkim-private-key",
    "bounce-signing-key",
    "whsec_seeded",
    "relay-password",
    "tls-private-key",
    "acme-account-key",
    "object-storage-key",
];

const SAVED: &str = "the seed is saved";

pub(crate) struct Seeded {
    pub(crate) domain: Domain,
    pub(crate) queued: Vec<Uuid>,
}

pub(crate) async fn fill(store: &Store) -> Seeded {
    let domain = fill_configuration(store).await;
    fill_history(store).await;
    let queued = fill_queue(store).await;
    fill_received_mail(store, &domain).await;
    fill_mailbox(store, &domain).await;
    store.storage.statistics.flush().await.expect(SAVED);
    Seeded { domain, queued }
}

pub(crate) fn tenant(id: Uuid, name: &str) -> Tenant {
    Tenant {
        id,
        name: name.to_owned(),
        slug: name.to_lowercase(),
        enabled: true,
        created_at: START,
        store_attachments: false,
        external_id: None,
        quota_bytes: None,
        policy_json: None,
        sending_address_id: None,
    }
}

pub(crate) fn dkim_key(store: &Store, domain_id: Uuid, selector: &str, secret: &str) -> DkimKey {
    DkimKey {
        id: ids::new_id(),
        domain_id,
        selector: selector.to_owned(),
        private_key_protected: store.protect(secret, SecretPurpose::DkimKey),
        public_key_base64: "PUBLIC".to_owned(),
        created_at: START,
        active: true,
        retired_at: None,
    }
}

pub(crate) fn message(received_at: OffsetDateTime, recipients: &[&str], raw: Bytes) -> AcceptedMessage {
    AcceptedMessage {
        message_id: ids::new_id_at(received_at),
        tenant_id: TENANT,
        source: MessageSource::Api,
        envelope_from: address("sender@example.com"),
        recipients: recipients
            .iter()
            .map(|recipient| AcceptedRecipient {
                delivery_id: ids::new_id_at(received_at),
                address: address(recipient),
            })
            .collect(),
        raw,
        received_at,
        expires_at: received_at + 30 * DAY,
        idempotency: None,
        remote_address: None,
        authenticated: None,
        headers_utf8: false,
        content: Some(MessageContent {
            subject: Some("Grüße".to_owned()),
            text: Some("line one\nline two".to_owned()),
            html: None,
            attachments: Vec::new(),
            truncated: false,
        }),
        retain_raw: true,
        sending_domain: Some("example.com".to_owned()),
        sending_domain_id: None,
        message_id_header: None,
        tags: Vec::new(),
    }
}

pub(crate) async fn accept(store: &Store, message: AcceptedMessage) -> IntakeResult {
    store.storage.queue.accept(message).await.expect("the message is answered")
}

pub(crate) fn idempotent(recipient: &str) -> AcceptedMessage {
    let key = IdempotencyKey { key: IDEMPOTENCY_KEY.to_owned(), fingerprint: None, lifetime: None };
    let message = message(START, &[recipient], Bytes::from_static(b"Subject: once\r\n\r\n"));
    AcceptedMessage { idempotency: Some(key), ..message }
}

fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).unwrap_or_else(|error| panic!("{text}: {error}"))
}

fn raw(seed: usize, size: usize) -> Bytes {
    Random::new(seed as u64).bytes(size).into()
}

async fn fill_configuration(store: &Store) -> Domain {
    let config = &store.storage.config;
    config.upsert_tenant(&tenant(TENANT, "Acme")).await.expect(SAVED);
    let domain = Domain {
        id: ids::new_id(),
        tenant_id: TENANT,
        name: "example.com".to_owned(),
        status: DomainStatus::Verified,
        return_path_host: Some("bounce.example.com".to_owned()),
        return_path_verified: true,
        created_at: START,
        last_checked_at: Some(START),
        next_check_at: Some(START + DAY),
        consecutive_failures: 0,
        temporary_failure_since: None,
        sending_paused: false,
        last_error: None,
    };
    config.upsert_domain(&domain).await.expect(SAVED);
    let checks = [("spf", "ok"), ("dkim", "missing"), ("dmarc", "invalid")].map(|(key, status)| DomainRecordCheck {
        domain_id: domain.id,
        record_key: key.to_owned(),
        status: status.to_owned(),
        found: None,
        checked_at: START,
    });
    config.replace_domain_record_checks(domain.id, &checks).await.expect(SAVED);
    for number in 0..20 {
        let suppression = Suppression {
            tenant_id: TENANT,
            address: format!("gone{number}@example.org"),
            reason: SuppressionReason::Manual,
            source: None,
            created_at: START,
            message_id: None,
        };
        config.add_suppression(&suppression).await.expect(SAVED);
    }

    let setting = Setting {
        key: "brand".to_owned(),
        tenant_id: Some(TENANT),
        value_json: r#"{"name":"Ä\u0001"}"#.to_owned(),
        updated_at: START,
    };
    config.set_setting(&setting).await.expect(SAVED);
    let bucket = TlsReportBucket {
        id: ids::new_id(),
        day: START.unix_timestamp() / 86_400,
        policy_domain: "partner.example".to_owned(),
        data_json: "{}".to_owned(),
        attempts: 2,
        created_at: START,
    };
    config.add_tls_report_buckets(&[bucket]).await.expect(SAVED);
    let counter = SendingCounter {
        scope: CounterScope::Tenant,
        tenant_id: TENANT,
        domain: String::new(),
        window: CounterWindow::Hour,
        window_index: START.unix_timestamp() / 3600,
        count: 17,
    };
    config.add_sending_counters(&[counter], 0, 0).await.expect(SAVED);
    fill_secrets(store, domain.id).await;
    domain
}

async fn fill_secrets(store: &Store, domain_id: Uuid) {
    let config = &store.storage.config;
    let [dkim, bounce, webhook, relay, tls, acme, objects] = SECRETS;
    config.add_dkim_key(&dkim_key(store, domain_id, "s1", dkim)).await.expect(SAVED);
    let key = VerpKey {
        key_id: 1,
        key_protected: store.protect(bounce, SecretPurpose::VerpKey),
        created_at: START,
        activates_at: START,
        retired_at: None,
    };
    config.add_verp_keys(&[key]).await.expect(SAVED);
    let key = ObjectEncryptionKey {
        key_id: 1,
        key_protected: store.protect(objects, SecretPurpose::ObjectEncryptionKey),
        created_at: START,
    };
    config.add_object_encryption_key(&key).await.expect(SAVED);
    let endpoint = WebhookEndpoint {
        id: ids::new_id(),
        tenant_id: TENANT,
        url: "https://hooks.example.com/mail".to_owned(),
        secret_protected: store.protect(webhook, SecretPurpose::WebhookSecret),
        event_types: vec!["*".to_owned()],
        enabled: true,
        disabled_reason: None,
        disabled_at: None,
        created_at: START,
        failing_since: None,
    };
    config.upsert_webhook_endpoint(&endpoint).await.expect(SAVED);
    let route = |name: &str, password| RelayRoute {
        id: ids::new_id(),
        name: name.to_owned(),
        host: "smtp.example".to_owned(),
        port: 587,
        tls_mode: "verify".to_owned(),
        user_name: Some("user".to_owned()),
        password_protected: password,
        priority: 10,
        enabled: true,
        domains: vec!["a.example".to_owned()],
        sending_domains: vec!["b.example".to_owned()],
    };
    let password = store.protect(relay, SecretPurpose::RelayPassword);
    for route in [route("backup", Some(password)), route("open", None)] {
        config.upsert_relay_route(&route).await.expect(SAVED);
    }

    let certificate = StoredCertificate {
        id: ids::new_id(),
        name: "default".to_owned(),
        subjects: vec!["mail.example.com".to_owned()],
        not_before: START - DAY,
        not_after: START + 60 * DAY,
        chain_pem: "chain".to_owned(),
        private_key_protected: store.protect(tls, SecretPurpose::TlsPrivateKey),
        source: "acme".to_owned(),
        thumbprint: "AB:CD".to_owned(),
        active: true,
        version: 0,
        created_at: START,
    };
    config.upsert_certificate(&certificate).await.expect(SAVED);
    let account = AcmeAccount {
        id: ids::new_id(),
        directory_url: "https://acme.example/directory".to_owned(),
        email: "ops@example.com".to_owned(),
        account_key_protected: store.protect(acme, SecretPurpose::AcmeAccountKey),
        account_url: None,
        created_at: START,
    };
    config.upsert_acme_account(&account).await.expect(SAVED);
}

async fn fill_history(store: &Store) {
    for day in (0..HISTORY_DAYS).rev() {
        let received_at = START - day * DAY;
        for number in 0..MESSAGES_PER_DAY {
            let raw = raw(number, 600);
            accept(store, message(received_at, &[&format!("reader{number}@example.org")], raw)).await;
        }

        for delivery_id in store.claim().await {
            let attempt = DeliveryAttempt {
                duration: Duration::from_millis(40),
                ..DeliveryAttempt::new(delivery_id, DeliveryOutcome::Delivered, received_at + MINUTE)
            };
            store.storage.queue.record_attempt(attempt).await.expect(SAVED);
        }

        let series = StatKey {
            hour_start: received_at,
            tenant_id: TENANT,
            sending_domain: "example.com".to_owned(),
            recipient_domain: "example.org".to_owned(),
        };
        store.storage.statistics.add(series, StatCounter::Delivered, 5);
    }
}

async fn fill_queue(store: &Store) -> Vec<Uuid> {
    let mut queued = Vec::new();
    for number in 0..QUEUED_MESSAGES {
        let recipients = [format!("a{number}@example.org"), format!("b{number}@example.net")];
        let size = if number == 1 { LARGE_BODY } else { 900 };
        let message = message(START, &[&recipients[0], &recipients[1]], raw(100 + number, size));
        queued.push(message.message_id);
        accept(store, message).await;
    }

    let claimed = store.claim().await;
    assert_eq!(claimed.len(), QUEUED_DELIVERIES);
    let outcome = DeliveryOutcome::Deferred { next_attempt_at: START + 10 * MINUTE };
    let deferred = DeliveryAttempt {
        message: Some("451 try again later".to_owned()),
        ..DeliveryAttempt::new(claimed[0], outcome, START)
    };
    store.storage.queue.record_attempt(deferred).await.expect(SAVED);
    store.storage.queue.release_owned_leases("worker").await.expect(SAVED);
    let IntakeResult::Accepted(message_id) = accept(store, idempotent("once@example.org")).await else {
        panic!("the key is new");
    };
    store.storage.queue.cancel(TENANT, message_id, None, START, None).await.expect(SAVED);

    let event = WebhookEventDraft {
        event_id: ids::new_id(),
        event_type: "message.bounced".to_owned(),
        payload_json: "{}".to_owned(),
    };
    store.storage.webhooks.enqueue(TENANT, &event, START).await.expect(SAVED);
    queued
}

async fn fill_received_mail(store: &Store, domain: &Domain) {
    let config = &store.storage.config;
    let settings =
        InboundDomainSettings { enabled: true, ..InboundDomainSettings::disabled(domain.id, domain.tenant_id, START) };
    config.upsert_inbound_settings(&settings).await.expect(SAVED);
    let route = InboundRoute {
        id: ids::new_id(),
        tenant_id: TENANT,
        domain_id: domain.id,
        name: "everything".to_owned(),
        order: 10,
        enabled: true,
        match_kind: InboundMatchKind::CatchAll,
        local_part: None,
        plus_addressing: false,
        action_kind: InboundActionKind::Store,
        webhook_endpoint_id: None,
        webhook_format: InboundWebhookFormat::Json,
        forward_to: Vec::new(),
        created_at: START,
        updated_at: START,
    };
    config.upsert_inbound_route(&route).await.expect(SAVED);
    let draft = |kind| InboundMessageDraft {
        id: ids::new_id_at(START),
        tenant_id: TENANT,
        domain_id: domain.id,
        domain: domain.name.clone(),
        received_at: START,
        remote_address: "203.0.113.9".to_owned(),
        helo: None,
        tls_used: true,
        envelope_from: "alice@sender.test".to_owned(),
        envelope_to: "support@example.com".to_owned(),
        subject: Some("Hello".to_owned()),
        auth: InboundAuthResults::NOT_CHECKED,
        disposition: InboundDmarcDisposition::None,
        route_id: Some(route.id),
        action_kind: kind,
        raw: raw(200, 1500),
        note: None,
    };
    let inbound = &store.storage.inbound;
    inbound.accept(vec![draft(InboundActionKind::Webhook)]).await.expect(SAVED);
    let limits = InboundClaimLimits::default();
    let claimed = inbound.claim_actions("worker", 10, START, MINUTE, &limits).await.expect(SAVED);
    let failed = InboundActionOutcome::new(InboundActionProgress::Failed, START);
    inbound.complete_action(claimed[0].message.id, "worker", failed).await.expect(SAVED);
    let received = [InboundActionKind::Webhook, InboundActionKind::Store].map(draft);
    inbound.accept(received.into()).await.expect(SAVED);
}

async fn fill_mailbox(store: &Store, domain: &Domain) {
    let mailbox = Mailbox {
        id: ids::new_id(),
        tenant_id: TENANT,
        domain_id: domain.id,
        address: "anna@example.com".to_owned(),
        display_name: "Anna".to_owned(),
        status: MailboxStatus::Active,
        quota_bytes: None,
        daily_send_limit: None,
        external_id: None,
        created_at: START,
        deleted_at: None,
    };
    store.storage.config.add_mailbox(&mailbox, &["hello@example.com".to_owned()], &[]).await.expect(SAVED);
    store.storage.mail.ensure_mailbox(TENANT, mailbox.id, START).await.expect(SAVED);
    let raw = raw(300, 2000);
    let message = NewMailMessage {
        id: ids::new_id_at(START),
        tenant_id: TENANT,
        mailbox_id: mailbox.id,
        destination: MailDestination::Role(MailFolderRole::Inbox),
        kind: MailMessageKind::Received,
        received_at: START,
        sent_at: None,
        message_id_header: None,
        in_reply_to: None,
        references: Vec::new(),
        subject: Some("Báo cáo".to_owned()),
        from_name: Some("Alice".to_owned()),
        from_address: Some("alice@example.org".to_owned()),
        addresses_json: r#"{"to":["anna@example.com"]}"#.to_owned(),
        snippet: "Hello there.".to_owned(),
        flags: MailFlags::NONE,
        keywords: Vec::new(),
        attachment_count: 0,
        structure_json: "{}".to_owned(),
        verdict_json: None,
        outbound_message_id: None,
        delivery_json: None,
        size: raw.len() as i64,
        raw,
        object_key: None,
        digest: vec![1; 32],
        search_terms: search_terms::of(["Báo cáo", "alice@example.org"]),
        quota_bytes: None,
        duplicate_rule: MailDuplicateRule::KeepBoth,
        written_to: Vec::new(),
    };
    store.storage.mail.add(vec![message]).await.expect(SAVED);
}
