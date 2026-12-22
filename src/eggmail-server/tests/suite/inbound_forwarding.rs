use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use bytes::Bytes;
use eggmail_auth::arc::{ArcChainResult, ArcFailure, ArcValidator, ArcValidatorOptions};
use eggmail_core::{BoxFuture, ids};
use eggmail_dkim::SigningKey;
use eggmail_dns::{DnsError, DnsResolver, DnsResponse, RecordType};
use eggmail_dsn::forward_hops::HEADER_NAME;
use eggmail_server::inbound::actions::ActionResult;
use eggmail_server::inbound::actions::forwarder::KEY_LIFETIME;
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, DomainStatus, IdempotencyKey, InboundActionState, InboundAuthResults,
    InboundMessageDraft, InboundVerdict, MessageSource, Suppression, SuppressionReason,
};
use eggmail_storage::rules::inbound_routing::forward_key;

use crate::action_rig::{DOMAIN, TARGET, runner_forwarding_with};
use crate::forward_rig::{ForwardRig, ForwardSetup, copy_in, fields_of, foreign_mail, mail_by, sealers_of};
use crate::intake_rig::address;
use crate::stores::{DAY, only};

const NO_CAPS: [(&str, &str); 3] = [
    ("Inbound:Forward:MaxQueuedMessagesPerTenant", "0"),
    ("Inbound:Forward:MaxQueuedBytesPerTenant", "0"),
    ("Inbound:Forward:MaxQueuedMessagesPerDomain", "0"),
];
const PLAIN: &str = "From: a@sender.test\r\nSubject: s\r\n\r\nbody\r\n";
const BACKLOG_FULL: &str = "forward_backlog_full";

fn with_cap(name: &'static str, value: &'static str) -> ForwardSetup<'static> {
    let caps = NO_CAPS.iter().map(|(known, zero)| if *known == name { (name, value) } else { (*known, *zero) });
    ForwardSetup { settings: caps.collect(), ..ForwardSetup::default() }
}

async fn suppress(rig: &ForwardRig, recipient: &str) {
    let suppression = Suppression {
        tenant_id: rig.inbox.tenant.id,
        address: recipient.to_owned(),
        reason: SuppressionReason::HardBounce,
        source: None,
        created_at: rig.inbox.store.now(),
        message_id: None,
    };
    rig.inbox.store.config.add_suppression(&suppression).await.expect("the address is suppressed");
}

#[derive(Default)]
struct SilentDns {
    questions: AtomicUsize,
}

impl DnsResolver for SilentDns {
    fn query<'a>(&'a self, _name: &'a str, _type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        self.questions.fetch_add(1, Ordering::Relaxed);
        Box::pin(std::future::pending())
    }
}

on_both_stores! {
    async fn a_forward_is_queued_with_our_envelope_and_our_marker_on_top(store) {
        let rig = ForwardRig::start(store).await;
        let raw = foreign_mail();
        let message = rig.inbox.receive(raw.as_str()).await;
        let result = rig.forward(&message, &raw).await;
        assert_eq!(rig.wakes.load(Ordering::Relaxed), 1);
        let copy = rig.queued_copy(&result).await;
        assert!(copy.starts_with("X-EggMail-Hops: 1; "), "{copy}");
        assert!(copy.ends_with(&raw), "{copy}");
        assert_eq!(rig.hop_marker.read_valid_hops(copy.as_bytes()), 1);

        let delivery = only(rig.deliveries().await);
        assert_eq!(delivery.source, MessageSource::Forward);
        assert_eq!(delivery.sending_domain.as_deref(), Some(DOMAIN));
        assert_eq!(delivery.recipient.to_string(), TARGET);
        assert_eq!(delivery.envelope_from.domain(), DOMAIN);
        assert!(rig.rewriter.verify(delivery.envelope_from.local_part(), rig.inbox.store.now()));
    }

    async fn one_received_message_is_forwarded_once_even_after_the_targets_changed(store) {
        let rig = ForwardRig::start_to(store, &["first@example.org"]).await;
        let message = rig.inbox.receive(foreign_mail()).await;
        let first = rig.forward(&message, &foreign_mail()).await;
        rig.inbox.change_route(|route| route.forward_to = vec!["second@example.org".to_owned()]).await;
        let again = rig.forward(&message, &foreign_mail()).await;
        assert_eq!(copy_in(&again), copy_in(&first));
        assert_eq!(rig.recipients().await, ["first@example.org"]);
    }

    async fn a_forward_is_remembered_for_30_days(store) {
        assert_eq!(KEY_LIFETIME, 30 * DAY);
        let rig = ForwardRig::start(store).await;
        let message = rig.inbox.receive(foreign_mail()).await;
        let first = copy_in(&rig.forward(&message, &foreign_mail()).await);
        rig.inbox.store.pass(29 * DAY);
        assert_eq!(copy_in(&rig.forward(&message, &foreign_mail()).await), first);
        rig.inbox.store.pass(2 * DAY);
        assert_ne!(copy_in(&rig.forward(&message, &foreign_mail()).await), first);
    }

    async fn the_empty_sender_stays_empty(store) {
        let rig = ForwardRig::start(store).await;
        let message = rig.inbox.receive_as(foreign_mail(), |draft| draft.envelope_from.clear()).await;
        copy_in(&rig.forward(&message, &foreign_mail()).await);
        assert!(only(rig.deliveries().await).envelope_from.is_null());
    }

    async fn a_long_or_international_sender_gets_a_short_address_of_ours(store) {
        let rig = ForwardRig::start(store).await;
        let long = "a-very-long-address-that-goes-on-and-on-and-on@\
            a-domain-name-that-is-also-quite-long.and-has-many-labels.example.org";
        for sender in [long, "ünïcode@sender.test"] {
            let from_there = |draft: &mut InboundMessageDraft| {
                draft.envelope_from = sender.to_owned();
            };
            let message = rig.inbox.receive_as(foreign_mail(), from_there).await;
            copy_in(&rig.forward(&message, &foreign_mail()).await);
            let envelope_from = only(rig.deliveries().await).envelope_from;
            assert!(envelope_from.local_part().len() <= 64, "{envelope_from}");
            assert!(rig.rewriter.verify(envelope_from.local_part(), rig.inbox.store.now()), "{envelope_from}");
        }
    }

    async fn an_unreadable_sender_is_a_failure_not_an_empty_sender(store) {
        let rig = ForwardRig::start(store).await;
        let mut message = rig.inbox.receive(foreign_mail()).await;
        message.envelope_from = "this is <not an address".to_owned();
        assert_eq!(rig.forward(&message, &foreign_mail()).await, ActionResult::Failed("srs_failed"));
        assert!(rig.deliveries().await.is_empty());
    }

    async fn suppressed_targets_are_left_out(store) {
        let rig = ForwardRig::start_to(store, &["one@example.org", "two@example.org"]).await;
        suppress(&rig, "ONE@example.org").await;
        copy_in(&rig.receive_and_forward(&foreign_mail()).await);
        assert_eq!(rig.recipients().await, ["two@example.org"]);
        suppress(&rig, "two@example.org").await;
        let nothing = rig.receive_and_forward(&foreign_mail()).await;
        assert_eq!(nothing, ActionResult::NothingToDo("all_targets_suppressed"));
        assert!(rig.deliveries().await.is_empty());
    }

    async fn a_target_that_would_come_back_here_is_refused(store) {
        let rig = ForwardRig::start(store).await;
        let other = rig.inbox.store.add_domain(&rig.inbox.tenant, "other.test", DomainStatus::Verified).await;
        rig.inbox.store.receive_at(&other, |_| {}).await;
        let local = ["x@example.com", "x@Example.COM", "x@bounces.egg.test", "x@other.test"];
        for target in local {
            rig.inbox.change_route(|route| route.forward_to = vec![TARGET.to_owned(), target.to_owned()]).await;
            let result = rig.receive_and_forward(&foreign_mail()).await;
            assert_eq!(result, ActionResult::Failed("forward_target_is_local"), "{target}");
        }

        for target in ["not an address", "x@[127.0.0.1]"] {
            rig.inbox.change_route(|route| route.forward_to = vec![target.to_owned()]).await;
            let result = rig.receive_and_forward(&foreign_mail()).await;
            assert_eq!(result, ActionResult::Failed("invalid_forward_target"), "{target}");
        }

        assert!(rig.deliveries().await.is_empty());
    }

    async fn nothing_in_the_message_decides_where_it_goes(store) {
        let rig = ForwardRig::start(store).await;
        let wishes = "Reply-To: evil@attacker.test\r\nBcc: evil2@attacker.test\r\n\
            Resent-To: evil3@attacker.test\r\nX-Forward-To: evil4@attacker.test\r\n";
        copy_in(&rig.receive_and_forward(&mail_by("alice@sender.test", wishes)).await);
        assert_eq!(rig.recipients().await, [TARGET]);
    }

    async fn what_waits_in_the_queue_is_capped_and_zero_is_no_cap(store) {
        let rig = ForwardRig::start_with(store, with_cap("Inbound:Forward:MaxQueuedMessagesPerTenant", "2")).await;
        for _ in 0..2 {
            copy_in(&rig.receive_and_forward(&foreign_mail()).await);
        }

        assert_eq!(rig.receive_and_forward(&foreign_mail()).await, ActionResult::retry(BACKLOG_FULL));
        assert_eq!(rig.deliveries().await.len(), 2);
    }

    async fn the_domain_has_a_cap_of_its_own(store) {
        let rig = ForwardRig::start_with(store, with_cap("Inbound:Forward:MaxQueuedMessagesPerDomain", "1")).await;
        copy_in(&rig.receive_and_forward(&foreign_mail()).await);
        assert_eq!(rig.receive_and_forward(&foreign_mail()).await, ActionResult::retry(BACKLOG_FULL));
    }

    async fn the_waiting_bytes_are_capped(store) {
        let raw = mail_by("alice@sender.test", &format!("X-Padding: {}\r\n", "x".repeat(3000)));
        let rig = ForwardRig::start_with(store, with_cap("Inbound:Forward:MaxQueuedBytesPerTenant", "7000")).await;
        for _ in 0..2 {
            copy_in(&rig.receive_and_forward(&raw).await);
        }

        assert_eq!(rig.receive_and_forward(&raw).await, ActionResult::retry(BACKLOG_FULL));
    }

    async fn a_key_taken_by_another_message_is_a_failure(store) {
        let rig = ForwardRig::start(store).await;
        let message = rig.inbox.receive(foreign_mail()).await;
        let now = rig.inbox.store.now();
        let recipient = AcceptedRecipient { delivery_id: ids::new_id_at(now), address: address("x@dest.example") };
        let squatter = AcceptedMessage {
            message_id: ids::new_id_at(now),
            tenant_id: rig.inbox.tenant.id,
            source: MessageSource::Api,
            envelope_from: address("me@example.com"),
            recipients: vec![recipient],
            headers_utf8: false,
            raw: Bytes::from_static(b"From: me@example.com\r\n\r\nx\r\n"),
            received_at: now,
            expires_at: now + DAY,
            idempotency: Some(IdempotencyKey { key: forward_key(message.id), fingerprint: None, lifetime: None }),
            remote_address: None,
            authenticated: None,
            content: None,
            retain_raw: false,
            sending_domain: Some(DOMAIN.to_owned()),
            sending_domain_id: Some(rig.inbox.domain.id),
            message_id_header: None,
            tags: Vec::new(),
        };
        rig.inbox.store.queue.accept(squatter).await.expect("the message is queued");
        let result = rig.forward(&message, &foreign_mail()).await;
        assert_eq!(result, ActionResult::Failed("forward_key_conflict"));
    }

    async fn a_forward_through_the_runner_frees_the_received_body(store) {
        let rig = ForwardRig::start(store).await;
        let ForwardRig { inbox, forwarder, .. } = rig;
        let runner = runner_forwarding_with(&inbox.store, forwarder);
        let message = inbox.receive(foreign_mail()).await;
        assert_eq!(runner.run_due().await.expect("claimed"), 1);
        let stored = inbox.message(message.id).await;
        assert_eq!((stored.action_state, stored.has_raw), (InboundActionState::Done, false));
        let copy = inbox.store.queued_message(stored.forward_message_id.expect("a copy")).await;
        assert!(copy.ends_with(&foreign_mail()), "{copy}");
    }

    async fn a_signing_key_is_only_used_for_its_own_tenant_and_domain(store) {
        let rig = ForwardRig::start(store).await;
        rig.add_signing_key().await;
        let tenant_id = rig.inbox.tenant.id;
        let sealers = sealers_of(&rig.inbox.store);
        let cases = [
            (tenant_id, "example.com", true),
            (tenant_id, "EXAMPLE.com.", true),
            (ids::new_id(), "example.com", false),
            (tenant_id, "sub.example.com", false),
        ];
        for (tenant_id, domain, is_found) in cases {
            let sealer = sealers.sealer_for(tenant_id, domain).await.expect("the keys are readable");
            assert_eq!(sealer.is_some(), is_found, "{domain}");
        }
    }
}

on_sqlite_store! {
    async fn a_message_forwarded_three_times_is_a_loop(store) {
        let rig = ForwardRig::start(store).await;
        let forwarded = |times: u16| {
            let marked = rig.hop_marker.apply(foreign_mail().as_bytes(), times).expect("a plain field");
            String::from_utf8(marked).expect("the message is ASCII")
        };
        assert_eq!(rig.receive_and_forward(&forwarded(3)).await, ActionResult::Failed("loop_detected"));
        assert!(rig.deliveries().await.is_empty());
        let copy = rig.copy_of(&forwarded(2)).await;
        assert_eq!(rig.hop_marker.read_valid_hops(copy.as_bytes()), 3);
    }

    async fn forged_markers_and_our_own_notes_do_not_leave_with_the_copy(store) {
        let rig = ForwardRig::start(store).await;
        let raw = "X-EggMail-Hops: 9; 0000000000000000\r\nX-EggMail-Hops: 2; 1111111111111111\r\n\
            X-EggMail-Dmarc: flagged\r\nx-eggmail-reputation: dnsbl=zone.test\r\nReceived: by egg.test\r\n\
            From: a@sender.test\r\nX-Other: kept\r\nSubject: s\r\n\r\nbody\r\n";
        let copy = rig.copy_of(raw).await;
        assert_eq!(fields_of(&copy, HEADER_NAME).len(), 1);
        assert!(copy.starts_with("X-EggMail-Hops: 1; "), "{copy}");
        let kept = "Received: by egg.test\r\nFrom: a@sender.test\r\nX-Other: kept\r\nSubject: s\r\n\r\nbody\r\n";
        assert!(copy.ends_with(&format!("\r\n{kept}")), "{copy}");
        assert!(!copy.to_lowercase().contains("x-eggmail-dmarc"), "{copy}");
        assert!(!copy.to_lowercase().contains("x-eggmail-reputation"), "{copy}");
    }

    async fn mail_that_claims_our_domain_needs_a_dmarc_pass(store) {
        let rig = ForwardRig::start(store).await;
        let ours = mail_by("ceo@example.com", "");
        let refused = [
            ours.clone(),
            mail_by("x@mail.example.com", ""),
            "From: Alice <alice@sender.test>\r\nFrom: CEO <ceo@example.com>\r\n\r\nbody\r\n".to_owned(),
            "From: Team: a@sender.test, ceo@example.com;\r\n\r\nbody\r\n".to_owned(),
            "From: <ceo@example.com\r\n\r\nbody\r\n".to_owned(),
        ];
        for raw in refused {
            let result = rig.forward_judged(&raw, InboundVerdict::Fail).await;
            assert_eq!(result, ActionResult::Failed("unauthenticated_local_sender"), "{raw}");
        }

        let display_name = "From: \"ceo@example.com\" <mallory@sender.test>\r\n\r\nbody\r\n";
        copy_in(&rig.forward_judged(display_name, InboundVerdict::Fail).await);
        copy_in(&rig.forward_judged(&foreign_mail(), InboundVerdict::Fail).await);
        copy_in(&rig.forward_judged(&ours, InboundVerdict::Pass).await);
    }

    async fn an_unsettled_dmarc_result_waits_only_for_our_own_domain(store) {
        let rig = ForwardRig::start(store).await;
        let waiting = rig.forward_judged(&mail_by("ceo@example.com", ""), InboundVerdict::TempError).await;
        assert_eq!(waiting, ActionResult::retry("dmarc_unsettled"));
        copy_in(&rig.forward_judged(&foreign_mail(), InboundVerdict::TempError).await);
    }

    async fn an_unusable_from_is_never_forwarded(store) {
        let rig = ForwardRig::start(store).await;
        let ambiguous = "From: ceo@example.com <x@evil.test>\r\nSubject: Hi\r\n\r\nbody\r\n";
        for raw in [ambiguous, "Subject: Hi\r\n\r\nbody\r\n", &foreign_mail()] {
            let result = rig.forward_judged(raw, InboundVerdict::PermError).await;
            assert_eq!(result, ActionResult::Failed("unusable_from"), "{raw}");
        }

        assert!(rig.deliveries().await.is_empty());
    }

    async fn the_arc_set_carries_our_own_results_not_what_a_sender_wrote(store) {
        let rig = ForwardRig::start(store).await;
        rig.add_signing_key().await;
        let raw = format!(
            "Authentication-Results: other.example; dmarc=pass header.from=sender.test\r\n\
             Authentication-Results: egg.test; spf=softfail smtp.mailfrom=sender.test; dkim=none; \
             dmarc=fail header.from=sender.test\r\n{PLAIN}"
        );
        let copy = rig.copy_of(&raw).await;
        let results = only(fields_of(&copy, "ARC-Authentication-Results"));
        assert!(results.starts_with("i=1; egg.test;") && results.contains("dmarc=fail"), "{results}");
        assert!(!results.contains("other.example") && !results.contains("dmarc=pass"), "{results}");
        let seal = only(fields_of(&copy, "ARC-Seal"));
        assert!(seal.contains("cv=none;") && seal.contains("d=example.com;"), "{seal}");
        let validator = ArcValidator::new(rig.dns.clone(), ArcValidatorOptions::default());
        assert!(validator.validate(copy.as_bytes()).await.is_pass(), "{copy}");
    }

    async fn without_results_of_ours_the_arc_set_is_made_of_the_recorded_verdicts(store) {
        let rig = ForwardRig::start(store).await;
        rig.add_signing_key().await;
        let raw = format!("Authentication-Results: EGG.TEST.evil.example; dmarc=pass\r\n{PLAIN}");
        let auth = InboundAuthResults {
            spf: InboundVerdict::Fail,
            dmarc: InboundVerdict::Fail,
            ..InboundAuthResults::NOT_CHECKED
        };
        let message = rig.inbox.receive_as(raw.as_str(), |draft| draft.auth = auth).await;
        let copy = rig.queued_copy(&rig.forward(&message, &raw).await).await;
        let results = only(fields_of(&copy, "ARC-Authentication-Results"));
        assert!(results.starts_with("i=1; egg.test; spf=fail"), "{results}");
        assert!(results.contains("dkim=none") && results.contains("dmarc=fail"), "{results}");
    }

    async fn a_chain_that_already_says_it_failed_is_not_sealed_again(store) {
        let rig = ForwardRig::start(store).await;
        rig.add_signing_key().await;
        let relay = rig.sealer(SigningKey::generate().expect("a key can be made"), "relay.test");
        let broken = ArcChainResult::failed(ArcFailure::SealMismatch, "broken earlier");
        let raw = rig.sealed_by(&relay, PLAIN, &broken).await;
        let copy = rig.copy_of(&raw).await;
        assert!(only(fields_of(&copy, "ARC-Seal")).contains("d=relay.test;"), "{copy}");
    }

    async fn a_chain_of_more_than_ten_sets_is_sealed_over_as_failed(store) {
        let rig = ForwardRig::start(store).await;
        let sealer = rig.sealer(rig.add_signing_key().await, DOMAIN);
        let validator = ArcValidator::new(rig.dns.clone(), ArcValidatorOptions::default());
        let mut raw = PLAIN.to_owned();
        for _ in 0..11 {
            let chain = validator.validate(raw.as_bytes()).await;
            raw = rig.sealed_by(&sealer, &raw, &chain).await;
        }

        let copy = rig.copy_of(&raw).await;
        let seals = fields_of(&copy, "ARC-Seal");
        assert_eq!(seals.len(), 12);
        assert!(seals[0].contains("i=12;") && seals[0].contains("cv=fail;"), "{}", seals[0]);
    }

    async fn a_chain_that_cannot_be_checked_in_time_is_sealed_over_as_failed(store) {
        let silent = Arc::new(SilentDns::default());
        let setup = ForwardSetup {
            arc_timeout: Some(Duration::from_millis(200)),
            resolver: Some(silent.clone()),
            ..ForwardSetup::default()
        };
        let rig = ForwardRig::start_with(store, setup).await;
        let sealer = rig.sealer(rig.add_signing_key().await, DOMAIN);
        let raw = rig.sealed_by(&sealer, PLAIN, &ArcChainResult::without_sets()).await;
        let copy = rig.copy_of(&raw).await;
        assert!(silent.questions.load(Ordering::Relaxed) > 0);
        let seals = fields_of(&copy, "ARC-Seal");
        assert!(seals[0].contains("i=2;") && seals[0].contains("cv=fail;"), "{}", seals[0]);
    }

    async fn a_key_that_cannot_be_used_does_not_stop_the_forward(store) {
        let rig = ForwardRig::start(store).await;
        rig.add_signing_key().await;
        let sql = "UPDATE dkim_key SET private_key_protected = x'00'";
        let file = rig.inbox.store.options.sqlite.data_directory.join("config.db");
        let connection = rusqlite::Connection::open(file).expect("the database opens");
        connection.execute_batch(sql).expect("the change is applied");
        let copy = rig.copy_of(PLAIN).await;
        assert!(fields_of(&copy, "ARC-Seal").is_empty());
        let logged = rig.inbox.store.logged();
        assert!(logged.iter().any(|line| line.contains("ARC sealing failed")), "{logged:?}");
    }
}
