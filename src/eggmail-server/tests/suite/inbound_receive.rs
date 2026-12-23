use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use eggmail_server::inbound::InboundConfiguration;
use eggmail_storage::records::{
    DomainStatus, InboundActionKind, InboundActionState, InboundAuthResults, InboundDmarcDisposition, InboundRoute,
    InboundVerdict, Mailbox,
};
use tokio::time::sleep;

use crate::inbound_rig::{
    ANYONE, CLIENT, InboundRig, InboundSetup, Mail, RouteTo, SENDER, SUPPORT, everything_stored, is_answered, mail,
    mail_from, route, stored_address,
};
use crate::intake_rig::{say, send};
use crate::mailbox_rig::mailbox_of;
use crate::stores::{HOUR, MINUTE};

on_both_stores! {
    async fn a_message_is_stored_with_its_route_verdicts_and_trace(store) {
        let rig = InboundRig::start(store).await;
        rig.publish_spf("sender.test", true);
        let message = Mail { subject: "Invoice =?utf-8?Q?caf=C3=A9?=", ..Mail::default() }.text();
        let reply = rig.deliver(SENDER, "Support@Example.ORG", &message).await;
        is_answered(&reply, 250, "2.0.0");
        assert_eq!(reply.lines().collect::<Vec<_>>(), ["Accepted"]);
        assert_eq!(rig.wakes.load(Ordering::Relaxed), 1);

        let received = rig.received_by_acme().await;
        assert_eq!((received.envelope_from.as_str(), received.envelope_to.as_str()), (SENDER, SUPPORT));
        assert_eq!((received.domain.as_str(), received.domain_id), ("example.org", rig.example_org.id));
        assert_eq!((received.action_kind, received.action_state), (InboundActionKind::Store, InboundActionState::Done));
        assert!(received.route_id.is_some() && received.has_raw && !received.tls_used);
        assert_eq!((received.remote_address.as_str(), received.helo.as_deref()), (CLIENT, Some("mail.sender.test")));
        assert_eq!(received.subject.as_deref(), Some("Invoice café"));
        assert_eq!(received.disposition, InboundDmarcDisposition::None);
        let expected = InboundAuthResults {
            spf: InboundVerdict::Pass,
            spf_domain: Some("sender.test".to_owned()),
            ..InboundAuthResults::NOT_CHECKED
        };
        assert_eq!(received.auth, expected);

        let raw = rig.store.received_raw(&received).await;
        assert!(raw.starts_with("Received: from mail.sender.test ([127.0.0.1])"), "{raw}");
        assert!(raw.ends_with(&message), "{raw}");
        let parts = [
            "for <Support@example.org>",
            "\r\nAuthentication-Results: mx.egg.test;",
            "spf=pass",
            "smtp.mailfrom=bob@sender.test",
            "smtp.helo=mail.sender.test",
            "dkim=none",
            "arc=none",
        ];
        for part in parts {
            assert!(raw.contains(part), "{part}: {raw}");
        }
    }

    async fn mail_for_domains_that_receive_nothing_here_is_refused(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        client.command("MAIL FROM:<bob@sender.test>", 250).await;
        let strangers = [
            "someone@gmail.com",
            "x@unknown.example",
            "x@registered-only.example",
            "x@sub.example.org",
            "x@example.org.evil.test",
        ];
        for stranger in strangers {
            let reply = client.command(&format!("RCPT TO:<{stranger}>"), 550).await;
            is_answered(&reply, 550, "5.7.1");
            assert!(reply.to_string().contains("Relaying denied"), "{stranger}: {reply}");
        }

        assert!(rig.has_received_nothing().await);
    }

    async fn an_address_without_an_enabled_route_does_not_exist(store) {
        let rig = InboundRig::start(store).await;
        let closed = route(&rig.acme, &rig.example_org, stored_address(5, "closed"));
        rig.store.add_route(InboundRoute { enabled: false, ..closed }).await;
        rig.refresh().await;
        for name in ["nobody", "closed"] {
            is_answered(&rig.deliver(SENDER, &format!("{name}@example.org"), &mail()).await, 550, "5.1.1");
        }
    }

    async fn postmaster_is_received_without_a_route(store) {
        let rig = InboundRig::start(store).await;
        assert_eq!(rig.deliver(SENDER, "Postmaster@example.org", &mail()).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.envelope_to.as_str(), received.route_id), ("postmaster@example.org", None));
        assert_eq!((received.action_kind, received.action_state), (InboundActionKind::Store, InboundActionState::Done));
        assert!(received.has_raw);
    }

    async fn a_route_for_postmaster_wins(store) {
        let rig = InboundRig::start(store).await;
        let to = RouteTo { action_kind: InboundActionKind::Discard, ..stored_address(1, "postmaster") };
        let discard = rig.store.add_route(route(&rig.acme, &rig.example_org, to)).await;
        rig.refresh().await;
        assert_eq!(rig.deliver(SENDER, "postmaster@example.org", &mail()).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.route_id, received.action_kind), (Some(discard), InboundActionKind::Discard));
        assert!(!received.has_raw);
    }

    async fn the_first_route_that_matches_decides_what_happens(store) {
        let rig = InboundRig::start(store).await;
        let sales = InboundRoute {
            plus_addressing: true,
            ..route(&rig.acme, &rig.example_org, stored_address(40, "sales"))
        };
        let sales = rig.store.add_route(sales).await;
        rig.refresh().await;
        let mut client = rig.connect().await;
        for name in ["billing-2026", "sales+promo", "old"] {
            let recipient = format!("{name}@example.org");
            assert_eq!(send(&mut client, SENDER, &[&recipient], &mail()).await.code(), 250, "{name}");
        }

        let billing = rig.store.received_by(&rig.acme, "billing-2026@example.org").await;
        let waits_to_be_forwarded = (InboundActionKind::Forward, InboundActionState::Pending);
        assert_eq!((billing.action_kind, billing.action_state), waits_to_be_forwarded);
        assert_eq!(billing.route_id, Some(rig.forward_route));
        assert_eq!(rig.store.received_by(&rig.acme, "sales+promo@example.org").await.route_id, Some(sales));
        let old = rig.store.received_by(&rig.acme, "old@example.org").await;
        assert_eq!((old.action_kind, old.action_state), (InboundActionKind::Discard, InboundActionState::Done));
        assert!(!old.has_raw);
    }

    async fn mail_waits_while_a_domain_is_unverified_or_its_tenant_suspended(store) {
        let rig = InboundRig::start(store).await;
        for recipient in ["anyone@pending.example", "anyone@suspended.example"] {
            is_answered(&rig.deliver(SENDER, recipient, &mail()).await, 450, "4.2.1");
        }

        let mut domain = rig.pending.clone();
        domain.status = DomainStatus::TemporaryFailure;
        rig.store.save_domain(domain).await;
        rig.refresh().await;
        assert_eq!(rig.deliver(SENDER, "anyone@pending.example", &mail()).await.code(), 250);
    }

    async fn a_report_from_the_null_sender_is_received_like_other_mail(store) {
        let rig = InboundRig::start(store).await;
        assert_eq!(rig.deliver("", SUPPORT, &mail_from("MAILER-DAEMON@sender.test")).await.code(), 250);
        assert_eq!(rig.received_by_acme().await.envelope_from, "");
    }

    async fn each_recipient_gets_a_copy_that_names_no_other(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        let recipients = [SUPPORT, ANYONE, "SUPPORT@example.org"];
        assert_eq!(send(&mut client, SENDER, &recipients, &mail()).await.code(), 250);
        let (acme, globex) = (rig.received_by_acme().await, rig.received_by_globex().await);
        assert_ne!(acme.id, globex.id);
        assert_eq!(globex.envelope_to, ANYONE);
        let (of_acme, of_globex) = (rig.store.received_raw(&acme).await, rig.store.received_raw(&globex).await);
        assert_eq!(of_acme, of_globex);
        let headers = rig.headers_of(&acme).await;
        assert!(!headers.contains("for <") && !headers.contains("example.net"), "{headers}");
    }

    async fn messages_on_one_connection_stay_apart(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        for (recipient, subject) in [(SUPPORT, "first"), (ANYONE, "second")] {
            let message = Mail { subject, ..Mail::default() }.text();
            assert_eq!(send(&mut client, SENDER, &[recipient], &message).await.code(), 250);
        }

        client.command("QUIT", 221).await;
        assert_eq!(rig.received_by_acme().await.subject.as_deref(), Some("first"));
        assert_eq!(rig.received_by_globex().await.subject.as_deref(), Some("second"));
    }

    async fn mail_is_put_off_until_the_domains_are_known(store) {
        let setup = InboundSetup { is_not_loaded: true, ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        is_answered(&rig.deliver_to_support(&mail()).await, 451, "4.3.0");
        rig.refresh().await;
        assert_eq!(rig.deliver_to_support(&mail()).await.code(), 250);
        rig.store.pass(6 * MINUTE);
        is_answered(&rig.deliver_to_support(&mail()).await, 451, "4.3.0");
    }

    async fn a_new_route_counts_after_the_next_refresh(store) {
        let rig = InboundRig::start(store).await;
        rig.store.add_route(route(&rig.acme, &rig.example_org, stored_address(50, "new"))).await;
        assert_eq!(rig.deliver(SENDER, "new@example.org", &mail()).await.code(), 550);
        rig.refresh().await;
        assert_eq!(rig.deliver(SENDER, "new@example.org", &mail()).await.code(), 250);
    }

    async fn a_change_reaches_the_running_refresh_at_once(store) {
        let rig = InboundRig::start(store).await;
        let configuration = Arc::clone(&rig.configuration);
        let running = tokio::spawn(async move { configuration.run().await });
        let added = rig.store.add_route(route(&rig.acme, &rig.example_org, stored_address(60, "signalled"))).await;
        let knows_the_route = |configuration: &InboundConfiguration| {
            let domain = configuration.find("EXAMPLE.org.").expect("a known domain");
            domain.configuration.routes.iter().any(|route| route.id == added)
        };
        rig.changes.note();
        while !knows_the_route(&rig.configuration) {
            sleep(Duration::from_millis(5)).await;
        }

        running.abort();
        rig.changes.note();
    }

    async fn a_storage_failure_leaves_the_message_with_the_sender(store) {
        let rig = InboundRig::start(store).await;
        let mailbox = Mailbox { domain_id: rig.example_org.id, ..mailbox_of(&rig.acme, "anna@example.org") };
        rig.store.save_mailbox(mailbox, &[]).await;
        rig.refresh().await;
        let mut client = rig.connect().await;
        client.begin_message(SENDER, &[SUPPORT]).await;
        client.command("DATA", 354).await;
        rig.store.storage.close().await;
        is_answered(&say(&mut client, &format!("{}.", mail())).await, 451, "4.3.0");
        is_answered(&rig.deliver_to_support(&mail()).await, 451, "4.3.0");
        let logged = rig.store.logged();
        let messages =
            ["Error inbound: message could not be stored", "Warning inbound: a recipient could not be checked"];
        for expected in messages {
            assert!(logged.iter().any(|line| line == expected), "{expected}: {logged:?}");
        }
    }

    async fn a_domain_is_stored_by_its_ascii_name(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:MaxMessagesPerMinute", "2")]).await;
        let books = rig.store.add_domain(&rig.acme, "xn--bcher-kva.example", DomainStatus::Verified).await;
        rig.store.receive_at(&books, |_| {}).await;
        rig.store.add_route(route(&rig.acme, &books, everything_stored(1))).await;
        rig.refresh().await;
        let mut client = rig.connect().await;
        let recipients = ["a@xn--bcher-kva.example", "b@XN--BCHER-KVA.EXAMPLE", "c@xn--bcher-kva.example"];
        assert_eq!(send(&mut client, SENDER, &recipients, &mail()).await.code(), 250);
        let received = rig.store.received(&rig.acme).await;
        assert_eq!(received.len(), 3);
        assert!(received.iter().all(|message| message.envelope_to.ends_with("@xn--bcher-kva.example")));

        assert_eq!(send(&mut client, SENDER, &["d@xn--bcher-kva.example"], &mail()).await.code(), 250);
        assert_eq!(send(&mut client, SENDER, &["e@xn--bcher-kva.example"], &mail()).await.code(), 450);
    }

    async fn internal_client_addresses_are_reported_once_an_hour_off_loopback(store) {
        let rig = InboundRig::start(store).await;
        let warnings = || rig.store.logged().iter().filter(|line| line.contains("look internal")).count();
        let door = rig.door_for("172.17.0.1");
        let mut client = door.connect("mail.sender.test").await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        assert_eq!(warnings(), 0);

        let [bridge, listener, public] = ["172.17.0.1", "172.17.0.2", "203.0.113.9"].map(|address| {
            address.parse().expect("an IP address")
        });
        rig.door.receiver.note_client(public, listener);
        assert_eq!(warnings(), 0);
        for _ in 0..3 {
            rig.door.receiver.note_client(bridge, listener);
        }

        assert_eq!(warnings(), 1);
        rig.store.pass(HOUR + MINUTE);
        rig.door.receiver.note_client(bridge, listener);
        assert_eq!(warnings(), 2);
    }
}
