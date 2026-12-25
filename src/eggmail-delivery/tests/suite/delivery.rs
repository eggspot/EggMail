use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{LogLevel, ids};
use eggmail_dkim::DkimStatus;
use eggmail_dns::MxResolverOptions;
use eggmail_dsn::DestinationCheck;
use eggmail_policy::{LimitSet, SendingLimitsOptions};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{
    Domain, GatewayConnection, MessageEventType, MessageSource, RelayRoute, Suppression, SuppressionReason,
};
use eggmail_testkit::RecordedLog;
use time::OffsetDateTime;

use crate::rig::{DAY, MX_HOST, Mail, RECIPIENT, RemoteOptions, Rig, RigOptions, SENDER, TENANT, domain, eventually};

const HOUR: Duration = Duration::from_secs(3_600);

#[tokio::test]
async fn a_queued_message_is_delivered_to_the_mail_host_of_the_domain_and_recorded() {
    let rig = Rig::start(RigOptions::default()).await;
    let delivered = rig.deliver_to(&[RECIPIENT]).await;
    let message = rig.remote.only_message();
    assert_eq!(message.sender, SENDER);
    assert_eq!(message.recipients, [RECIPIENT]);
    assert!(message.text().contains("Subject: Hello"));
    assert_eq!(delivered.recipient.as_deref(), Some(RECIPIENT));
    assert_eq!(delivered.smtp_code, Some(250));
    assert_eq!(delivered.route.as_deref(), Some("direct"));
    assert_eq!(delivered.mx_host.as_deref(), Some(MX_HOST));
    eventually("the queue is empty", async || rig.waiting().await == 0).await;
}

#[tokio::test]
async fn recipients_in_one_domain_share_a_transaction_up_to_the_limit_of_recipients() {
    let recipients = ["a@dest.example", "b@dest.example", "c@dest.example"];
    for (limit, transactions) in [(100, 1), (2, 2)] {
        let mut options = RigOptions::default();
        options.delivery.max_recipients_per_transaction = limit;
        let rig = Rig::start(options).await;
        let message_id = rig.send_to(&recipients).await;
        rig.wait_for(message_id, MessageEventType::Delivered, 3).await;
        let messages = rig.remote.messages();
        assert_eq!(messages.len(), transactions, "{limit}");
        let mut received: Vec<_> = messages.into_iter().flat_map(|message| message.recipients).collect();
        received.sort();
        assert_eq!(received, recipients, "{limit}");
    }
}

#[tokio::test]
async fn tls_is_used_when_the_mail_host_offers_it_even_with_a_certificate_nobody_trusts() {
    let remote = RemoteOptions { offers_start_tls: true, ..RemoteOptions::default() };
    let rig = Rig::start(RigOptions { remote, ..RigOptions::default() }).await;
    let tls = rig.deliver_to(&[RECIPIENT]).await.tls.expect("the details of the session");
    assert!(rig.remote.only_message().is_encrypted);
    assert!(tls.used && !tls.verified);
}

#[tokio::test]
async fn a_recipient_refused_for_good_is_suppressed_and_reported_to_the_sender_while_the_others_are_delivered() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.route_bounces_to_the_remote();
    rig.remote.answer_recipients(|recipient| {
        recipient.starts_with("gone@").then(|| Reply::new(550, Some("5.1.1"), "No such user"))
    });
    let message_id = rig.send_to(&["gone@dest.example", "ok@dest.example"]).await;
    let bounced = rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(bounced.recipient.as_deref(), Some("gone@dest.example"));
    assert_eq!(bounced.enhanced_code.as_deref(), Some("5.1.1"));
    rig.event(message_id, MessageEventType::Delivered).await;
    assert!(rig.is_suppressed("gone@dest.example").await);
    assert!(!rig.is_suppressed("ok@dest.example").await);

    eventually("the sender is told", async || !rig.remote.messages_to(SENDER).is_empty()).await;
    let report = rig.remote.messages_to(SENDER).remove(0);
    assert_eq!(report.sender, "");
    assert!(report.text().contains("Final-Recipient: rfc822; gone@dest.example"));
}

#[tokio::test]
async fn a_temporary_refusal_keeps_the_delivery_for_a_later_attempt() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.remote.refuse_messages_with(Reply::new(451, Some("4.7.1"), "Greylisted, try again later"));
    let message_id = rig.send_to(&[RECIPIENT]).await;
    let deferred = rig.event(message_id, MessageEventType::Deferred).await;
    assert_eq!(deferred.smtp_code, Some(451));
    assert!(deferred.message.expect("the reply").contains("Greylisted"));
    eventually("deferred", async || rig.queue().await.deferred == 1).await;
    assert!(rig.queue().await.oldest_due_at.expect("a next attempt") > OffsetDateTime::now_utc());
}

#[tokio::test]
async fn an_unreachable_mail_host_is_tried_again_later() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.add_hosts("away.example", &[(10, "down.away.example")]);
    let message_id = rig.send_to(&["rcpt@away.example"]).await;
    rig.event(message_id, MessageEventType::Deferred).await;
    assert!(!rig.has_event(message_id, MessageEventType::Bounced).await);
}

#[tokio::test]
async fn a_domain_that_takes_no_mail_is_a_permanent_failure() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.dns.mx("nullmx.example", 0, ".").mx("nohost.example", 10, "mx.nohost.example");
    for (domain, enhanced_code) in [("nullmx.example", "5.1.10"), ("nohost.example", "5.1.2")] {
        let message_id = rig.send_to(&[&format!("rcpt@{domain}")]).await;
        let bounced = rig.event(message_id, MessageEventType::Bounced).await;
        assert_eq!(bounced.enhanced_code.as_deref(), Some(enhanced_code), "{domain}");
    }
}

#[tokio::test]
async fn a_delivery_past_its_lifetime_expires_without_an_attempt() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let lifetime = Duration::from_millis(1);
    let message_id = rig.send(Mail { lifetime, ..Mail::to(&[RECIPIENT]) }).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    rig.start_engine();
    rig.event(message_id, MessageEventType::Expired).await;
    assert!(rig.remote.messages().is_empty());
}

#[tokio::test]
async fn a_suppressed_recipient_is_not_sent_to() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let suppression = Suppression {
        tenant_id: TENANT,
        address: "blocked@dest.example".to_owned(),
        reason: SuppressionReason::Manual,
        source: Some("test".to_owned()),
        created_at: OffsetDateTime::now_utc(),
        message_id: None,
    };
    rig.config().add_suppression(&suppression).await.expect("the suppression is saved");
    let message_id = rig.send_to(&["blocked@dest.example", "fine@dest.example"]).await;
    rig.start_engine();
    rig.event(message_id, MessageEventType::Suppressed).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(rig.remote.only_message().recipients, ["fine@dest.example"]);
}

#[tokio::test]
async fn people_still_write_to_somebody_who_left_a_list() {
    let rig = Rig::prepare(RigOptions::default()).await;
    let left = Suppression {
        tenant_id: TENANT,
        address: RECIPIENT.to_owned(),
        reason: SuppressionReason::Unsubscribe,
        source: None,
        created_at: OffsetDateTime::now_utc(),
        message_id: None,
    };
    rig.config().add_suppression(&left).await.expect("the suppression is saved");
    let of_a_program = rig.send(Mail::to(&[RECIPIENT])).await;
    let of_a_person = rig.send(Mail { source: MessageSource::Mailbox, ..Mail::to(&[RECIPIENT]) }).await;
    rig.start_engine();
    rig.event(of_a_program, MessageEventType::Suppressed).await;
    rig.event(of_a_person, MessageEventType::Delivered).await;
}

#[tokio::test]
async fn the_envelope_sender_is_a_signed_bounce_address_at_the_return_path_that_fits() {
    let long_name = format!("{0}.{0}.{0}.example", "a".repeat(60));
    let cases = [
        ("example.org", None, false, "@bounces.egg.test"),
        ("example.org", Some("bounce.example.org".to_owned()), false, "@bounces.egg.test"),
        ("example.org", Some("bounce.example.org".to_owned()), true, "@bounce.example.org"),
        (long_name.as_str(), Some(format!("bounce.{long_name}")), true, "@bounces.egg.test"),
    ];
    for (name, return_path_host, return_path_verified, expected_host) in cases {
        let (options, tokens) = RigOptions::with_bounce_domain("bounces.egg.test");
        let rig = Rig::start(options).await;
        let sending_domain = Domain { return_path_host, return_path_verified, ..domain(name) };
        rig.config().upsert_domain(&sending_domain).await.expect("the domain is saved");
        let mail = Mail { sending_domain: name.to_owned(), ..Mail::to(&[RECIPIENT]) };
        let message_id = rig.send(mail).await;
        rig.event(message_id, MessageEventType::Delivered).await;
        let sender = rig.remote.only_message().sender;
        let local_part = sender.strip_suffix(expected_host).expect("an address at the expected host");
        let token = tokens.decode(local_part, OffsetDateTime::now_utc(), HOUR).expect("a valid token");
        assert_eq!(token.tenant_id, TENANT);
        assert!(token.is_for_domain(sending_domain.id), "{name}");
        assert_eq!(tokens.check_destination(&token, "dest.example"), DestinationCheck::Match);
        assert_eq!(tokens.check_destination(&token, "other.example"), DestinationCheck::Mismatch);
    }
}

#[tokio::test]
async fn mail_of_a_linked_server_and_mail_that_goes_through_a_gateway_keep_their_sender() {
    let (options, _) = RigOptions::with_bounce_domain("bounces.egg.test");
    let rig = Rig::start(options).await;
    let from_a_linked_server = Mail { source: MessageSource::Gateway, ..Mail::to(&[RECIPIENT]) };
    let message_id = rig.send(from_a_linked_server).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(rig.remote.only_message().sender, SENDER);

    let connected = domain("home.example");
    let connection = GatewayConnection {
        id: ids::new_id(),
        url: "https://mail.example.org".to_owned(),
        name: "Laptop".to_owned(),
        secret_protected: vec![1],
        domain_id: connected.id,
        address: "anna@home.example".to_owned(),
        created_at: connected.created_at,
    };
    let unused_route = RelayRoute {
        id: connection.id,
        name: "gateway-home.example".to_owned(),
        host: "mail.example.org".to_owned(),
        port: 465,
        tls_mode: "implicit".to_owned(),
        user_name: None,
        password_protected: None,
        priority: 1,
        enabled: false,
        domains: vec!["*".to_owned()],
        sending_domains: vec![connected.name.clone()],
    };
    rig.config().add_gateway_connection(&connection, &connected, &unused_route).await.expect("the connection is saved");
    let (from, sending_domain) = (connection.address.clone(), connected.name.clone());
    let message_id = rig.send(Mail { from, sending_domain, ..Mail::to(&["other@dest.example"]) }).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(rig.remote.messages_to("other@dest.example")[0].sender, connection.address);
}

#[tokio::test]
async fn messages_of_one_sending_domain_share_a_bounce_address_within_an_hour() {
    let (options, tokens) = RigOptions::with_bounce_domain("bounces.egg.test");
    let rig = Rig::start(options).await;
    let sending_domain = domain("example.org");
    rig.config().upsert_domain(&sending_domain).await.expect("the domain is saved");
    for number in 0..4 {
        rig.deliver_to(&[&format!("rcpt{number}@dest.example")]).await;
    }

    let mut senders: Vec<_> = rig.remote.messages().into_iter().map(|message| message.sender).collect();
    assert_eq!(senders.len(), 4);
    senders.dedup();
    assert!(senders.len() <= 2, "one address, or two when the hour turned: {senders:?}");
    for sender in senders {
        let (local_part, _) = sender.split_once('@').expect("an address");
        let token = tokens.decode(local_part, OffsetDateTime::now_utc(), 2 * HOUR).expect("a valid token");
        assert!(token.is_for_domain(sending_domain.id));
    }
}

#[tokio::test]
async fn a_message_is_signed_with_the_active_key_of_its_sending_domain() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.publish_signing_key("example.org").await;
    rig.deliver_to(&[RECIPIENT]).await;
    let message = rig.remote.only_message();
    assert!(message.text().starts_with("DKIM-Signature:"));
    let signatures = rig.verified_signatures(&message.body).await;
    assert_eq!(signatures.iter().map(|signature| signature.status).collect::<Vec<_>>(), [DkimStatus::Pass]);
}

#[tokio::test]
async fn a_sending_limit_holds_mail_without_an_attempt() {
    let tenant = LimitSet { per_hour: Some(1), per_day: None };
    let limits = SendingLimitsOptions { tenant, ..SendingLimitsOptions::default() };
    let rig = Rig::start(RigOptions { limits, ..RigOptions::default() }).await;
    rig.deliver_to(&["a@dest.example"]).await;
    eventually("the queue is empty", async || rig.waiting().await == 0).await;
    let held = rig.send_to(&["b@dest.example"]).await;
    rig.until_held().await;
    assert_eq!(rig.remote.messages().len(), 1);
    for event_type in [MessageEventType::Deferred, MessageEventType::Delivered, MessageEventType::Bounced] {
        assert!(!rig.has_event(held, event_type).await, "{}", event_type.name());
    }

    let claimed = rig.claimable_in(2 * DAY).await;
    assert_eq!(claimed.iter().map(|delivery| delivery.attempt).collect::<Vec<_>>(), [0]);
    let reason = claimed[0].last_error.as_deref().expect("the reason");
    assert!(reason.starts_with("held by sending limit: "), "{reason}");
}

#[tokio::test]
async fn mail_to_a_host_in_an_internal_network_waits_and_is_never_bounced_or_suppressed() {
    for address in ["10.0.0.5", "192.168.1.9", "169.254.169.254", "127.0.0.1"] {
        let log = Arc::new(RecordedLog::default());
        let options = RigOptions { mx: MxResolverOptions::default(), log: log.clone(), ..RigOptions::default() };
        let rig = Rig::start(options).await;
        rig.dns.mx("internal.example", 10, "mx.internal.example").address("mx.internal.example", address);
        let recipient = "user@internal.example";
        let message_id = rig.send_to(&[recipient]).await;
        let deferred = rig.event(message_id, MessageEventType::Deferred).await;
        assert_eq!((deferred.smtp_code, deferred.enhanced_code.as_deref()), (Some(451), Some("4.4.4")));
        assert!(deferred.message.expect("the reason").contains("Delivery:AllowPrivateMxAddresses"));
        assert!(!rig.has_event(message_id, MessageEventType::Bounced).await);
        assert!(!rig.is_suppressed(recipient).await);
        assert_eq!(rig.remote.connections(), 0, "{address}");
        let warnings = log.at(LogLevel::Warning);
        assert!(warnings.iter().any(|entry| entry.message.contains("internal.example")), "{warnings:?}");
        eventually("deferred", async || rig.queue().await.deferred == 1).await;
    }
}

#[tokio::test]
async fn mail_to_an_internal_network_expires_with_the_reason_and_without_a_suppression() {
    let rig = Rig::start(RigOptions { mx: MxResolverOptions::default(), ..RigOptions::default() }).await;
    rig.dns.mx("internal.example", 10, "mx.internal.example").address("mx.internal.example", "10.0.0.5");
    let recipient = "user@internal.example";
    let lifetime = Duration::from_millis(600);
    let message_id = rig.send(Mail { lifetime, ..Mail::to(&[recipient]) }).await;
    rig.event(message_id, MessageEventType::Expired).await;
    let reasons: String = rig.events(message_id).await.into_iter().filter_map(|event| event.message).collect();
    assert!(reasons.contains("Delivery:AllowPrivateMxAddresses"), "{reasons}");
    assert!(!rig.has_event(message_id, MessageEventType::Bounced).await);
    assert!(!rig.is_suppressed(recipient).await);
}
