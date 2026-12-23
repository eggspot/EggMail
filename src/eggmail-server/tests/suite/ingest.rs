use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_core::ids;
use eggmail_dsn::BounceTokens;
use eggmail_mime::inspection;
use eggmail_server::bounces::{BounceAddresses, BounceMailbox, BounceProcessor};
use eggmail_server::error::ServerError;
use eggmail_server::ingest::{Ingest, IngestServices, Wake, replies};
use eggmail_server::security::auth_throttle::{AuthThrottle, AuthThrottleOptions, user_key};
use eggmail_server::security::passwords;
use eggmail_server::submission::attachment_choice;
use eggmail_smtp_protocol::sasl::encode_base64;
use eggmail_smtp_protocol::{PlainCredentials, Reply};
use eggmail_smtp_server::{ListenerMode, ListenerOptions, ListenerRole, MailGate, ServerOptions, SmtpServer};
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{
    DeliveryAttempt, DeliveryOutcome, Domain, DomainStatus, MessageSource, Setting, SmtpCredential, Tenant,
};
use eggmail_storage::{StorageError, StorageErrorKind};
use eggmail_testkit::{LocalhostTls, PlainSecrets, RawSmtpClient, RecordedLog};
use eggmail_webhooks::events;

use crate::gateway_rig::gateway_on;
use crate::intake_rig::{
    BOUNCE_DOMAIN, Changes, bounce_tokens, complaint, delivery_status, domain_of, mail_submission, send,
    submission_options, submitter_with,
};
use crate::settings_rig::valid;
use crate::stores::{START, TestStore, lines_of, only};

const PASSWORD: &str = "s3cret-pass";
const MAX_RECIPIENTS: usize = 100;
const MAX_FAILURES: usize = 5;
const REMOTE_SENDER: &str = "mailer-daemon@remote.example";

struct Intake {
    store: TestStore,
    acme: Tenant,
    tokens: BounceTokens,
    changes: Changes,
    throttle: Arc<AuthThrottle>,
    wakes: Arc<AtomicUsize>,
    server: SmtpServer,
}

fn listener(name: &str, mode: ListenerMode, role: ListenerRole) -> ListenerOptions {
    ListenerOptions { address: IpAddr::V4(Ipv4Addr::LOCALHOST), ..ListenerOptions::new(name, 0, mode, role) }
}

fn credential_of(tenant: &Tenant, user_name: &str, enabled: bool) -> SmtpCredential {
    SmtpCredential {
        id: ids::new_id(),
        tenant_id: tenant.id,
        user_name: user_name.to_owned(),
        password_hash: passwords::hash_with(PASSWORD, 2000.try_into().expect("not zero")),
        enabled,
        created_at: START,
    }
}

fn return_path_domain(tenant: &Tenant, name: &str, is_verified: bool) -> Domain {
    Domain {
        return_path_host: Some(format!("bounce.{name}")),
        return_path_verified: is_verified,
        ..domain_of(tenant, name, DomainStatus::Verified)
    }
}

impl Intake {
    async fn start(store: TestStore) -> Self {
        let acme = store.add_sending_tenant("Acme", "example.org").await;
        let globex = store.add_sending_tenant("Globex", "globex.test").await;
        store.add_domain(&acme, "pending.example", DomainStatus::Pending).await;
        store.save_domain(return_path_domain(&acme, "dedicated.example", true)).await;
        store.save_domain(return_path_domain(&acme, "unverified-path.example", false)).await;
        let credentials = [
            credential_of(&acme, "acme-user", true),
            credential_of(&acme, "acme-disabled", false),
            credential_of(&globex, "globex-user", true),
        ];
        for credential in credentials {
            store.config.upsert_smtp_credential(&credential).await.expect("the credential is saved");
        }

        let tokens = bounce_tokens();
        let clock = store.clock.clone();
        let bounces = BounceMailbox {
            addresses: BounceAddresses::new(Some(BOUNCE_DOMAIN), tokens.clone(), store.config.clone(), clock.clone()),
            processor: BounceProcessor::new(
                tokens.clone(),
                Arc::clone(&store.storage),
                clock.clone(),
                store.log.clone(),
            ),
        };
        let limits = AuthThrottleOptions { max_failures: MAX_FAILURES, ..AuthThrottleOptions::default() };
        let throttle = Arc::new(AuthThrottle::new(clock.clone(), store.log.clone(), limits, None));
        let (submitter, changes) = submitter_with(&store, submission_options());
        let wakes = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&wakes);
        let wake_delivery: Wake = Arc::new(move || {
            counted.fetch_add(1, Ordering::Relaxed);
        });
        let submitter = Arc::new(submitter);
        let services = IngestServices {
            config: store.config.clone(),
            mail: mail_submission(&store, Arc::clone(&submitter), Arc::clone(&wake_delivery)),
            submitter,
            throttle: Arc::clone(&throttle),
            bounces: Arc::new(bounces),
            gateway: gateway_on(
                &store,
                &valid(&[]).gateway,
                Arc::new(PlainSecrets),
                MailGate::default(),
                Arc::clone(&wake_delivery),
            ),
            max_recipients: MAX_RECIPIENTS,
            wake_delivery,
            log: store.log.clone(),
        };
        let options = ServerOptions {
            host_name: "egg.test".to_owned(),
            max_recipients: MAX_RECIPIENTS,
            auth_failure_delay: Duration::ZERO,
            certificates: Some(LocalhostTls::shared().server_certificates()),
            listeners: vec![
                listener("submission", ListenerMode::StartTls, ListenerRole::Submission),
                listener("bounce", ListenerMode::Plain, ListenerRole::Bounce),
            ],
            ..ServerOptions::default()
        };
        let server = SmtpServer::start(options, Ingest::new(services, None), clock, store.log.clone());
        let server = server.unwrap_or_else(|error| panic!("the server starts: {error:?}"));
        Self { store, acme, tokens, changes, throttle, wakes, server }
    }

    async fn connect(&self, listener: &str) -> RawSmtpClient {
        let address = self.server.address_of(listener).expect("a listener");
        let mut client = RawSmtpClient::connect(address).await;
        client.expect(220).await;
        client.ehlo().await;
        client
    }

    async fn connect_encrypted(&self) -> RawSmtpClient {
        let mut client = self.connect("submission").await;
        client.command("STARTTLS", 220).await;
        client.start_tls().await.expect("an encrypted connection");
        client.ehlo().await;
        client
    }

    async fn sign_in(&self) -> RawSmtpClient {
        let mut client = self.connect_encrypted().await;
        client.command(&sign_in_command("acme-user", PASSWORD), 235).await;
        client
    }

    async fn report_to(&self, recipient: &str, report: &str) -> Reply {
        let mut client = self.connect("bounce").await;
        send(&mut client, REMOTE_SENDER, &[recipient], report).await
    }

    fn bounce_address(&self, host: &str) -> String {
        self.tokens.address(self.acme.id, ids::new_id(), host, self.store.now(), Some("dest.example"))
    }

    async fn queued(&self) -> usize {
        self.store.claim_deliveries().await.len()
    }
}

fn sign_in_command(user: &str, password: &str) -> String {
    let credentials =
        PlainCredentials { authorization_id: String::new(), user_name: user.to_owned(), password: password.to_owned() };
    format!("AUTH PLAIN {}", credentials.initial_response())
}

fn message_from(sender: &str, subject: &str) -> String {
    format!("From: {sender}\r\nTo: rcpt@dest.example\r\nSubject: {subject}\r\n\r\nbody of {subject}\r\n")
}

on_both_stores! {
    async fn a_submission_is_completed_queued_and_recorded(store) {
        let intake = Intake::start(store).await;
        let mut client = intake.sign_in().await;
        let message = "From: Acme <news@example.org>\r\nTo: rcpt@dest.example\r\nBcc: hidden@dest.example\r\n\
            Subject: =?utf-8?Q?Hello_=C3=BC?=\r\nMIME-Version: 1.0\r\n\
            Content-Type: text/plain; charset=utf-8\r\n\r\nPlain body\r\n";
        let recipients = ["rcpt@dest.example", "hidden@dest.example"];
        let reply = send(&mut client, "news@example.org", &recipients, message).await;
        assert_eq!(reply.code(), 250, "{reply}");
        assert_eq!(intake.wakes.load(Ordering::Relaxed), 1);

        let deliveries = intake.store.claim_deliveries().await;
        let mut queued: Vec<_> = deliveries.iter().map(|delivery| delivery.recipient.to_string()).collect();
        queued.sort();
        assert_eq!(queued, ["hidden@dest.example", "rcpt@dest.example"]);
        for delivery in &deliveries {
            assert_eq!(delivery.sending_domain.as_deref(), Some("example.org"));
            assert_eq!((delivery.source, delivery.tenant_id), (MessageSource::Smtp, intake.acme.id));
        }

        let id = deliveries[0].message_id;
        assert!(reply.to_string().contains(&format!("Queued as {}", ids::compact(id))), "{reply}");
        let raw = intake.store.queued_message(id).await;
        assert!(raw.starts_with("Received: from client.test") && raw.contains("ESMTPSA"), "{raw}");
        assert!(raw.contains("Message-ID: <") && !raw.to_lowercase().contains("bcc:"), "{raw}");
        let content = intake.store.recorded_content(&intake.acme, id).await;
        assert_eq!(content.subject.as_deref(), Some("Hello ü"));
        assert_eq!(content.text.as_deref(), Some("Plain body\r\n"));
    }

    async fn messages_of_two_sessions_stay_apart(store) {
        let intake = Intake::start(store).await;
        let mut sessions = [("first", intake.sign_in().await), ("second", intake.sign_in().await)];
        for number in 0..6 {
            for (name, client) in &mut sessions {
                let subject = format!("{name}-{number}");
                let (one, other) = (format!("{subject}@dest.example"), format!("extra-{subject}@dest.example"));
                let recipients = if number % 2 == 0 { vec![one.as_str()] } else { vec![one.as_str(), other.as_str()] };
                let message = message_from("news@example.org", &subject);
                let reply = send(client, "news@example.org", &recipients, &message).await;
                assert_eq!(reply.code(), 250, "{subject}: {reply}");
            }
        }

        let deliveries = intake.store.claim_deliveries().await;
        assert_eq!(deliveries.len(), 18);
        for delivery in &deliveries {
            let raw = intake.store.queued_message(delivery.message_id).await;
            let content = intake.store.recorded_content(&intake.acme, delivery.message_id).await;
            let subject = content.subject.expect("a subject");
            assert!(delivery.recipient.as_str().contains(&subject), "{subject}: {}", delivery.recipient);
            assert!(raw.contains(&format!("Subject: {subject}\r\n")), "{raw}");
            assert!(raw.ends_with(&format!("\r\n\r\nbody of {subject}\r\n")), "{raw}");
            assert_eq!(raw.matches("Received: ").count(), 1, "{raw}");
            let of_message = deliveries.iter().filter(|other| other.message_id == delivery.message_id).count();
            let names_the_recipient = raw.contains(&format!("for <{subject}@dest.example>"));
            assert_eq!(names_the_recipient, of_message == 1, "{raw}");
            assert_eq!(raw.contains("for <"), of_message == 1, "{raw}");
        }
    }

    async fn utf8_in_the_headers_is_noted_for_the_delivery(store) {
        let intake = Intake::start(store).await;
        let mut client = intake.sign_in().await;
        client.command("MAIL FROM:<news@example.org> SMTPUTF8 BODY=8BITMIME", 250).await;
        client.command("RCPT TO:<rcpt1@dest.example>", 250).await;
        client.command("DATA", 354).await;
        client.command(&format!("{}.", message_from("news@example.org", "Grüße aus München")), 250).await;
        let encoded = message_from("news@example.org", "=?utf-8?Q?Gr=C3=BC=C3=9Fe?=");
        let reply = send(&mut client, "news@example.org", &["rcpt2@dest.example"], &encoded).await;
        assert_eq!(reply.code(), 250, "{reply}");
        for delivery in intake.store.claim_deliveries().await {
            let is_international = delivery.recipient.as_str() == "rcpt1@dest.example";
            assert_eq!(delivery.headers_utf8, is_international, "{}", delivery.recipient);
            let raw = intake.store.queued_message(delivery.message_id).await;
            assert_eq!(inspection::has_valid_utf8_headers(raw.as_bytes()), is_international);
        }
    }

    async fn a_credential_sends_only_for_the_domains_of_its_tenant(store) {
        let intake = Intake::start(store).await;
        let senders = [
            "x@pending.example",
            "x@other.example",
            "boss@globex.test",
            "BOSS@GLOBEX.TEST",
            "boss@example.org.evil.test",
            "\"boss@example.org\"@globex.test",
            "boss@xn--example-9d0b.org",
        ];
        let mut client = intake.sign_in().await;
        for sender in senders {
            let reply = send(&mut client, sender, &["rcpt@dest.example"], &message_from(sender, "s")).await;
            assert_eq!(reply.code(), 550, "{sender}: {reply}");
        }

        let spoofed = message_from("CEO <ceo@globex.test>", "s");
        let reply = send(&mut client, "boss@example.org", &["rcpt@dest.example"], &spoofed).await;
        assert_eq!(reply.code(), 550, "{reply}");
        assert_eq!(intake.queued().await, 0);
    }

    async fn nobody_sends_through_the_submission_listener_without_signing_in(store) {
        let intake = Intake::start(store).await;
        let clients = [intake.connect("submission").await, intake.connect_encrypted().await];
        for mut client in clients {
            client.command("MAIL FROM:<boss@example.org>", 530).await;
            client.command("RCPT TO:<victim@elsewhere.example>", 503).await;
            client.command("DATA", 503).await;
            for sender in ["", "postmaster@egg.test", "x@bounces.egg.test"] {
                client.command(&format!("MAIL FROM:<{sender}>"), 530).await;
            }
        }

        assert_eq!(intake.queued().await, 0);
    }

    async fn a_password_is_refused_before_the_connection_is_encrypted(store) {
        let intake = Intake::start(store).await;
        let mut client = intake.connect("submission").await;
        client.command(&sign_in_command("acme-user", PASSWORD), 538).await;
        client.command("STARTTLS", 220).await;
        client.start_tls().await.expect("the session can still be encrypted");
    }

    async fn every_failed_sign_in_gets_the_same_answer(store) {
        let intake = Intake::start(store).await;
        let mut globex = intake.store.config.tenant_by_slug("globex").await.expect("readable").expect("known");
        globex.enabled = false;
        intake.store.config.upsert_tenant(&globex).await.expect("the tenant is saved");
        let attempts = [
            ("acme-user", "wrong"),
            ("nobody", "wrong"),
            ("acme-disabled", PASSWORD),
            ("globex-user", PASSWORD),
        ];
        let mut answers = Vec::new();
        for (user, password) in attempts {
            let mut client = intake.connect_encrypted().await;
            answers.push(client.command(&sign_in_command(user, password), 535).await.to_string());
        }

        answers.dedup();
        only(answers);
    }

    async fn hostile_credentials_are_a_failed_sign_in(store) {
        let intake = Intake::start(store).await;
        for hostile in ["\0", "a\0b", "\u{1}", "é", "'; DROP TABLE smtp_credential; --"] {
            for (user, password) in [(hostile, "x"), ("acme-user", hostile)] {
                let mut client = intake.connect_encrypted().await;
                client.command("AUTH LOGIN", 334).await;
                client.command(&encode_base64(user), 334).await;
                client.command(&encode_base64(password), 535).await;
            }

            let user = user_key("acme-user");
            let check = intake.throttle.check(&["127.0.0.1", &user]).await;
            intake.throttle.record_success(&check, &["127.0.0.1", &user]).await;
        }

        intake.sign_in().await;
    }

    async fn repeated_failures_lock_the_account_for_every_way_to_sign_in(store) {
        let intake = Intake::start(store).await;
        let mut attacker = intake.connect_encrypted().await;
        for attempt in 0..MAX_FAILURES {
            attacker.command(&sign_in_command("acme-user", &format!("guess-{attempt}")), 535).await;
        }

        let mut owner = intake.connect_encrypted().await;
        owner.command(&sign_in_command("acme-user", PASSWORD), 454).await;
        let user = user_key("acme-user");
        assert!(intake.throttle.check(&["203.0.113.5", &user]).await.is_locked_out());
        assert_eq!(intake.queued().await, 0);
    }

    async fn size_and_recipient_limits_are_answered_before_anything_is_queued(store) {
        let intake = Intake::start(store).await;
        let mut client = intake.sign_in().await;
        client.command("MAIL FROM:<boss@example.org> SIZE=999999999999", 552).await;
        client.command("RSET", 250).await;
        client.command("MAIL FROM:<boss@example.org>", 250).await;
        for number in 0..MAX_RECIPIENTS {
            client.command(&format!("RCPT TO:<r{number}@dest.example>"), 250).await;
        }

        client.command("RCPT TO:<one-too-many@dest.example>", 452).await;
        assert_eq!(intake.queued().await, 0);
    }

    async fn a_storage_failure_asks_the_client_to_try_again(store) {
        let intake = Intake::start(store).await;
        let mut client = intake.sign_in().await;
        intake.store.storage.close().await;
        let message = message_from("news@example.org", "s");
        let reply = send(&mut client, "news@example.org", &["rcpt@dest.example"], &message).await;
        assert_eq!(reply.code(), 451, "{reply}");
        let logged = intake.store.logged();
        let expected = "Error ingest: message could not be accepted";
        assert!(logged.iter().any(|line| line == expected), "{logged:?}");
        let mut other = intake.connect_encrypted().await;
        other.command(&sign_in_command("acme-user", PASSWORD), 451).await;
    }

    async fn the_attachment_setting_of_the_tenant_counts_for_smtp_too(store) {
        let store = store.reopen_with(|options| {
            options.content.allow_attachment_storage = true;
            options.content.store_attachments = true;
        }).await;
        let intake = Intake::start(store).await;
        let mut client = intake.sign_in().await;
        let message = "From: news@example.org\r\nSubject: With a file\r\nMIME-Version: 1.0\r\n\
            Content-Type: application/octet-stream; name=a.bin\r\nContent-Disposition: attachment\r\n\r\ndata\r\n";
        for (choice, is_kept) in [(None, true), (Some(false), false)] {
            if let Some(choice) = choice {
                let setting = Setting {
                    key: attachment_choice::SETTING_KEY.to_owned(),
                    tenant_id: Some(intake.acme.id),
                    value_json: choice.to_string(),
                    updated_at: START,
                };
                intake.store.config.set_setting(&setting).await.expect("the setting is saved");
                intake.changes.content_settings.note();
            }

            let reply = send(&mut client, "news@example.org", &["rcpt@dest.example"], message).await;
            assert_eq!(reply.code(), 250, "{reply}");
            let delivery = only(intake.store.claim_deliveries().await);
            let attempt = DeliveryAttempt::new(delivery.delivery_id, DeliveryOutcome::Delivered, intake.store.now());
            intake.store.queue.record_attempt(attempt).await.expect("the attempt is recorded");
            let detail = intake.store.history.message(intake.acme.id, delivery.message_id).await.expect("readable");
            assert_eq!(detail.expect("the message is recorded").raw_retained, is_kept);
        }
    }

    async fn a_report_to_a_bounce_address_suppresses_the_recipient(store) {
        let store = store.reopen_with(|options| {
            options.history.mode = HistoryMode::StatsOnly;
        }).await;
        let intake = Intake::start(store).await;
        intake.store.add_webhook_for(&intake.acme, &[events::BOUNCED]).await;
        let hosts = [(BOUNCE_DOMAIN, "gone1@dest.example"), ("bounce.dedicated.example", "gone2@dest.example")];
        for (host, recipient) in hosts {
            let address = intake.bounce_address(host);
            let report = delivery_status(&address, recipient, Some("<orig@egg.test>"));
            let reply = intake.report_to(&address, &report).await;
            assert_eq!(reply.code(), 250, "{host}: {reply}");
            assert!(intake.store.is_suppressed(&intake.acme, recipient).await, "{host}");
            let call = only(intake.store.webhook_calls().await);
            assert_eq!(call.event_type, events::BOUNCED);
            assert!(call.payload_json.contains(recipient), "{}", call.payload_json);
            assert!(call.payload_json.contains("\"asynchronous\":true"), "{}", call.payload_json);
        }

        let address = intake.bounce_address(BOUNCE_DOMAIN);
        let reply = intake.report_to(&address, &complaint(&address, "reader@dest.example", "<orig@egg.test>")).await;
        assert_eq!(reply.code(), 250, "{reply}");
        assert!(intake.store.is_suppressed(&intake.acme, "reader@dest.example").await);
        assert_eq!(intake.queued().await, 0);
    }

    async fn the_bounce_listener_relays_for_nobody(store) {
        let intake = Intake::start(store).await;
        let forged = bounce_tokens().address(intake.acme.id, ids::new_id(), BOUNCE_DOMAIN, START, None);
        let hosts = [
            "bounce.unverified-path.example",
            "bounce.nosuch.example",
            "mail.dedicated.example",
            "bounce.bounce.dedicated.example",
            "dedicated.example",
            "bounces.egg.test.evil.example",
        ];
        let mut recipients: Vec<String> = hosts.iter().map(|host| intake.bounce_address(host)).collect();
        recipients.push(forged);
        recipients.push(format!("{}@{BOUNCE_DOMAIN}", "a".repeat(60)));
        let others = [
            "victim@elsewhere.example",
            "boss@example.org",
            "postmaster@example.org",
            "abuse@example.org",
            "user@bounces.egg.test",
            "bounce+AAAA@bounces.egg.test",
            "\"a@b\"@bounces.egg.test",
            "someone@bounce.dedicated.example",
            "postmaster@bounce.dedicated.example",
        ];
        recipients.extend(others.map(str::to_owned));
        for recipient in recipients {
            let report = delivery_status(&recipient, "gone@dest.example", None);
            let reply = intake.report_to(&recipient, &report).await;
            assert_eq!(reply.code(), 550, "{recipient}: {reply}");
        }

        assert_eq!(intake.queued().await, 0);
        assert!(!intake.store.is_suppressed(&intake.acme, "gone@dest.example").await);
        for name in ["postmaster", "Abuse"] {
            let mail = message_from("x@remote.example", "question");
            let reply = intake.report_to(&format!("{name}@{BOUNCE_DOMAIN}"), &mail).await;
            assert_eq!(reply.code(), 250, "{name}: {reply}");
        }
    }

    async fn a_storage_failure_at_a_bounce_address_is_temporary(store) {
        let intake = Intake::start(store).await;
        let (host, shared) = ("bounce.dedicated.example", intake.bounce_address(BOUNCE_DOMAIN));
        intake.store.storage.close().await;
        assert_eq!(intake.report_to(&intake.bounce_address(host), "Subject: x\r\n\r\n").await.code(), 451);
        let report = delivery_status(&shared, "gone@dest.example", None);
        assert_eq!(intake.report_to(&shared, &report).await.code(), 451);
    }
}

#[test]
fn a_full_disk_has_its_own_answer() {
    let cases = [
        (StorageErrorKind::Full, 452, "Error ingest: message could not be accepted: the disk is full"),
        (StorageErrorKind::Unavailable, 451, "Error ingest: message could not be accepted"),
        (StorageErrorKind::Failed, 451, "Error ingest: message could not be accepted"),
    ];
    for (kind, code, expected) in cases {
        let log = RecordedLog::default();
        let error = ServerError::from(StorageError::new(kind, "trouble"));
        let reply = replies::to_failure(&log, "ingest", "message could not be accepted", &error);
        assert_eq!(reply.code(), code, "{kind:?}");
        assert_eq!(lines_of(&log), [expected], "{kind:?}");
    }
}
