use eggmail_dns::RecordType;
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{InboundActionKind, InboundDmarcAction, InboundDmarcDisposition, InboundVerdict};

use crate::inbound_rig::{
    ANYONE, InboundRig, InboundSetup, Mail, SENDER, SUPPORT, is_answered, mail, mail_from, mail_with,
};
use crate::intake_rig::send;
use crate::stores::TestStore;

const QUICK: (&str, &str) = ("Inbound:Verification:Timeout", "00:00:00.400");
const TRUSTS_FORWARDER: [(&str, &str); 1] = [("Inbound:Arc:TrustedSealers:0", "forwarder.test")];

impl InboundRig {
    async fn start_rejecting(store: TestStore, settings: &[(&'static str, &'static str)]) -> Self {
        let rig = Self::start_with_settings(store, settings).await;
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Reject).await;
        rig
    }

    async fn start_hanging(store: TestStore, hangs_for: fn(&str) -> bool) -> Self {
        let setup = InboundSetup { settings: vec![QUICK], hangs_for: Some(hangs_for), ..InboundSetup::default() };
        Self::start_with(store, setup).await
    }

    async fn reject_too(&self) {
        self.act_on_dmarc(&self.example_org, InboundDmarcAction::Reject).await;
    }

    fn publish_failing(&self, domain: &str, policy: &str) {
        self.publish_spf(domain, false);
        self.publish_dmarc(domain, policy);
    }

    async fn deliver_to_both(&self, message: &str) -> Reply {
        send(&mut self.connect().await, SENDER, &[SUPPORT, ANYONE], message).await
    }
}

on_both_stores! {
    async fn an_aligned_spf_pass_is_a_dmarc_pass(store) {
        let rig = InboundRig::start(store).await;
        rig.publish_spf("sender.test", true);
        rig.publish_dmarc("sender.test", "reject");
        assert_eq!(rig.deliver_to_support(&mail()).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.auth.spf, received.auth.dmarc), (InboundVerdict::Pass, InboundVerdict::Pass));
        assert_eq!(received.auth.dmarc_policy.as_deref(), Some("reject"));
        let headers = rig.headers_of(&received).await;
        assert!(headers.contains("dmarc=pass") && headers.contains("header.from=sender.test"), "{headers}");
    }

    async fn an_aligned_signature_passes_when_spf_fails(store) {
        let rig = InboundRig::start(store).await;
        rig.publish_failing("sender.test", "reject");
        assert_eq!(rig.deliver_to_support(&rig.dkim_sign(&mail(), "sender.test", "s1")).await.code(), 250);
        let received = rig.received_by_acme().await;
        let verdicts = (received.auth.spf, received.auth.dkim, received.auth.dmarc);
        assert_eq!(verdicts, (InboundVerdict::Fail, InboundVerdict::Pass, InboundVerdict::Pass));
        assert_eq!(received.auth.dkim_domain.as_deref(), Some("sender.test"));
        assert!(rig.headers_of(&received).await.contains("dkim=pass"));
    }

    async fn a_broken_signature_alone_refuses_nothing(store) {
        let rig = InboundRig::start_rejecting(store, &[]).await;
        rig.publish_spf("sender.test", false);
        let message = Mail { body: "original", ..Mail::default() }.text();
        let tampered = rig.dkim_sign(&message, "sender.test", "s1").replace("original", "tampered");
        assert_eq!(rig.deliver_to_support(&tampered).await.code(), 250);
        let received = rig.received_by_acme().await;
        let verdicts = (received.auth.spf, received.auth.dkim, received.auth.dmarc);
        assert_eq!(verdicts, (InboundVerdict::Fail, InboundVerdict::Fail, InboundVerdict::None));
    }

    async fn a_null_sender_is_checked_by_the_name_of_its_server(store) {
        let rig = InboundRig::start(store).await;
        rig.publish_spf("mail.sender.test", true);
        let message = mail_from("MAILER-DAEMON@mail.sender.test");
        assert_eq!(rig.deliver("", SUPPORT, &message).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.auth.spf_helo, received.auth.spf), (InboundVerdict::Pass, InboundVerdict::Pass));
        assert_eq!(received.auth.spf_domain.as_deref(), Some("mail.sender.test"));
        assert!(rig.headers_of(&received).await.contains("smtp.helo=mail.sender.test"));
    }

    async fn a_mapped_client_address_is_checked_as_ipv4(store) {
        let rig = InboundRig::start(store).await;
        rig.dns.txt("sender.test", "v=spf1 ip4:198.51.100.7 -all");
        let door = rig.door_for("::ffff:198.51.100.7");
        let mut client = door.connect("mail.sender.test").await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.auth.spf, received.remote_address.as_str()), (InboundVerdict::Pass, "198.51.100.7"));
    }

    async fn a_failure_is_recorded_flagged_or_refused_as_the_domain_asks(store) {
        let rig = InboundRig::start(store).await;
        let cases = [
            (InboundDmarcAction::RecordOnly, "reject", Some(false)),
            (InboundDmarcAction::Flag, "reject", Some(true)),
            (InboundDmarcAction::Flag, "quarantine", Some(true)),
            (InboundDmarcAction::Flag, "none", Some(false)),
            (InboundDmarcAction::Reject, "quarantine", Some(true)),
            (InboundDmarcAction::Reject, "none", Some(false)),
            (InboundDmarcAction::Reject, "reject", None),
        ];
        for (number, (action, policy, is_flagged)) in cases.into_iter().enumerate() {
            let domain = format!("sender{number}.test");
            rig.publish_failing(&domain, policy);
            rig.act_on_dmarc(&rig.example_org, action).await;
            let sender = format!("bob@{domain}");
            let reply = rig.deliver(&sender, SUPPORT, &mail_from(&sender)).await;
            let received = rig.store.received(&rig.acme).await;
            let received = received.iter().find(|message| message.envelope_from == sender);
            let Some(is_flagged) = is_flagged else {
                is_answered(&reply, 550, "5.7.1");
                assert!(reply.to_string().contains(&format!("Rejected by the DMARC policy of {domain}")), "{reply}");
                assert!(received.is_none());
                continue;
            };
            assert_eq!(reply.code(), 250, "{action:?} {policy}: {reply}");
            let received = received.expect("the message is received");
            assert_eq!(received.auth.dmarc, InboundVerdict::Fail, "{action:?} {policy}");
            assert_eq!(received.auth.dmarc_policy.as_deref(), Some(policy));
            assert_eq!(received.disposition == InboundDmarcDisposition::Flagged, is_flagged, "{action:?} {policy}");
            assert_eq!(received.action_kind, InboundActionKind::Store);
            let headers = rig.headers_of(received).await;
            assert_eq!(headers.contains("X-EggMail-Dmarc: flagged\r\n"), is_flagged, "{action:?} {policy}: {headers}");
        }
    }

    async fn mail_is_refused_only_when_every_recipient_wants_that(store) {
        let rig = InboundRig::start_rejecting(store, &[]).await;
        rig.publish_failing("sender.test", "reject");
        assert_eq!(rig.deliver_to_both(&mail()).await.code(), 250);
        let (acme, globex) = (rig.received_by_acme().await, rig.received_by_globex().await);
        assert_eq!(acme.disposition, InboundDmarcDisposition::Flagged);
        assert_eq!(globex.disposition, InboundDmarcDisposition::None);
        assert!(rig.headers_of(&acme).await.contains("X-EggMail-Dmarc: flagged"));
        assert!(!rig.headers_of(&globex).await.contains("X-EggMail-Dmarc"));

        rig.act_on_dmarc(&rig.example_net, InboundDmarcAction::Reject).await;
        is_answered(&rig.deliver_to_both(&mail()).await, 550, "5.7.1");
        rig.received_by_acme().await;
    }

    async fn an_unreadable_policy_puts_mail_off_only_where_it_could_refuse(store) {
        let rig = InboundRig::start_rejecting(store, &[]).await;
        rig.publish_spf("sender.test", false);
        rig.dns.fail("_dmarc.sender.test", RecordType::TXT);
        is_answered(&rig.deliver_to_support(&mail()).await, 451, "4.7.0");
        assert!(rig.has_received_nothing().await);

        assert_eq!(rig.deliver_to_both(&mail()).await.code(), 250);
        for received in [rig.received_by_acme().await, rig.received_by_globex().await] {
            assert_eq!(received.auth.dmarc, InboundVerdict::TempError);
            assert_eq!(received.disposition, InboundDmarcDisposition::None);
        }
    }

    async fn a_failure_waits_for_a_check_that_could_still_pass(store) {
        let rig = InboundRig::start_rejecting(store, &[]).await;
        rig.publish_dmarc("victim.test", "reject");
        rig.publish_spf("elsewhere.test", false);
        rig.dns.fail("attacker.test", RecordType::TXT);
        rig.dns.fail("victim.test", RecordType::TXT);
        let forged = mail_from("ceo@victim.test");
        let signed_by_another = rig.dkim_sign(&forged, "other.test", "s1");
        rig.dns.fail("s1._domainkey.other.test", RecordType::TXT);
        let signed_by_the_domain = rig.dkim_sign(&forged, "victim.test", "s2");
        rig.dns.fail("s2._domainkey.victim.test", RecordType::TXT);
        let cases = [
            ("x@attacker.test", &forged, 550),
            ("x@victim.test", &forged, 451),
            ("x@elsewhere.test", &signed_by_another, 550),
            ("x@elsewhere.test", &signed_by_the_domain, 451),
        ];
        for (sender, message, code) in cases {
            assert_eq!(rig.deliver(sender, SUPPORT, message).await.code(), code, "{sender}");
        }

        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Flag).await;
        assert_eq!(rig.deliver("x@attacker.test", SUPPORT, &forged).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!(received.auth.dmarc, InboundVerdict::Fail);
        assert_eq!(received.disposition, InboundDmarcDisposition::Flagged);
    }

    async fn checks_that_take_too_long_are_temporary_errors(store) {
        let rig = InboundRig::start_hanging(store, |_| true).await;
        rig.reject_too().await;
        assert_eq!(rig.deliver(SENDER, ANYONE, &mail()).await.code(), 250);
        let received = rig.received_by_globex().await;
        let verdicts = (received.auth.spf, received.auth.dkim, received.auth.dmarc);
        assert_eq!(verdicts, (InboundVerdict::TempError, InboundVerdict::None, InboundVerdict::TempError));
        assert!(rig.headers_of(&received).await.contains("spf=temperror"));
        is_answered(&rig.deliver_to_support(&mail()).await, 451, "4.7.0");
        assert!(rig.store.received(&rig.acme).await.is_empty());
    }

    async fn a_slow_signature_check_matters_only_for_a_signature_of_the_sender(store) {
        let rig = InboundRig::start_hanging(store, |name| name.contains("_domainkey")).await;
        rig.reject_too().await;
        rig.publish_dmarc("victim.test", "reject");
        rig.publish_spf("elsewhere.test", false);
        let forged = mail_from("ceo@victim.test");
        for (signer, code) in [("other.test", 550), ("victim.test", 451)] {
            let message = rig.dkim_sign(&forged, signer, "s1");
            assert_eq!(rig.deliver("x@elsewhere.test", SUPPORT, &message).await.code(), code, "{signer}");
        }
    }

    async fn a_slow_arc_check_puts_off_no_message_that_passed(store) {
        let rig = InboundRig::start_hanging(store, |name| name.contains("arc1._domainkey")).await;
        rig.reject_too().await;
        rig.publish_spf("sender.test", true);
        rig.publish_dmarc("sender.test", "reject");
        let message = rig.arc_seal(&mail(), "hop.test", "spf=pass").await;
        assert_eq!(rig.deliver_to_support(&message).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.auth.arc, received.auth.dmarc), (InboundVerdict::TempError, InboundVerdict::Pass));
        assert!(rig.headers_of(&received).await.contains("arc=temperror"));
    }

    async fn a_slow_policy_cannot_use_up_the_time_of_another(store) {
        let rig = InboundRig::start_hanging(store, |name| name == "_dmarc.attacker.test").await;
        rig.publish_dmarc("victim.test", "reject");
        let orders = ["x@attacker.test, ceo@victim.test", "ceo@victim.test, x@attacker.test"];
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Flag).await;
        for from in orders {
            assert_eq!(rig.deliver("x@attacker.test", SUPPORT, &mail_from(from)).await.code(), 250, "{from}");
        }

        for received in rig.store.received(&rig.acme).await {
            assert_eq!(received.disposition, InboundDmarcDisposition::Flagged);
        }

        rig.reject_too().await;
        for from in orders {
            is_answered(&rig.deliver("x@attacker.test", SUPPORT, &mail_from(from)).await, 550, "5.7.1");
        }
    }

    async fn the_strictest_from_domain_decides(store) {
        let rig = InboundRig::start_rejecting(store, &[]).await;
        rig.publish_spf("sender.test", true);
        rig.publish_dmarc("victim.test", "reject");
        rig.publish_dmarc("relaxed.test", "none");
        rig.dns.fail("_dmarc.broken.test", RecordType::TXT);
        let two_fields = mail_with("From: ceo@victim.test\r\n");
        let reply = rig.deliver_to_support(&two_fields).await;
        is_answered(&reply, 550, "5.7.1");
        assert!(reply.to_string().contains("victim.test"), "{reply}");
        let cases = [("ceo@victim.test, x@broken.test", 550), ("a@relaxed.test, b@broken.test", 451)];
        for (from, code) in cases {
            assert_eq!(rig.deliver("x@attacker.test", SUPPORT, &mail_from(from)).await.code(), code, "{from}");
        }

        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Flag).await;
        let message = mail_from("ceo@victim.test, x@broken.test");
        assert_eq!(rig.deliver("x@attacker.test", SUPPORT, &message).await.code(), 250);
        assert_eq!(rig.received_by_acme().await.disposition, InboundDmarcDisposition::Flagged);
    }

    async fn mail_without_a_usable_from_counts_as_a_failure(store) {
        let rig = InboundRig::start(store).await;
        let message = "Subject: no from\r\n\r\nbody\r\n";
        assert_eq!(rig.deliver_to_support(message).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!(received.auth.dmarc, InboundVerdict::PermError);
        assert_eq!(received.disposition, InboundDmarcDisposition::None);
        assert!(rig.headers_of(&received).await.contains("dmarc=permerror"));

        rig.reject_too().await;
        is_answered(&rig.deliver_to_support(message).await, 554, "5.6.0");
        assert_eq!(rig.deliver_to_both(message).await.code(), 250);
        assert_eq!(rig.received_by_globex().await.disposition, InboundDmarcDisposition::None);
        let of_acme = rig.store.received(&rig.acme).await;
        assert!(of_acme.iter().any(|message| message.disposition == InboundDmarcDisposition::Flagged));
    }

    async fn a_forwarder_is_believed_only_when_it_is_trusted(store) {
        let rig = InboundRig::start_rejecting(store, &[]).await;
        rig.publish_failing("sender.test", "reject");
        let vouched = rig.arc_seal(&mail(), "forwarder.test", "dmarc=pass header.from=sender.test").await;
        assert_eq!(rig.deliver_to_support(&vouched).await.code(), 550);
        assert_eq!(rig.deliver(SENDER, ANYONE, &vouched).await.code(), 250);
        assert_eq!(rig.received_by_globex().await.auth.arc, InboundVerdict::Pass);
    }

    async fn a_trusted_forwarder_can_vouch_for_the_sender(store) {
        let rig = InboundRig::start_rejecting(store, &TRUSTS_FORWARDER).await;
        rig.publish_failing("sender.test", "reject");
        let vouched = rig.arc_seal(&mail(), "forwarder.test", "dmarc=pass header.from=sender.test").await;
        assert_eq!(rig.deliver_to_support(&vouched).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.auth.dmarc, received.auth.arc), (InboundVerdict::Fail, InboundVerdict::Pass));
        assert_eq!(received.disposition, InboundDmarcDisposition::None);
        assert!(rig.headers_of(&received).await.contains("arc=pass"));
    }

    async fn a_trusted_forwarder_vouches_for_nothing_else(store) {
        let rig = InboundRig::start_rejecting(store, &TRUSTS_FORWARDER).await;
        rig.publish_failing("sender.test", "reject");
        rig.publish_dmarc("other.test", "reject");
        for results in ["dmarc=fail header.from=sender.test", "dmarc=pass header.from=elsewhere.test"] {
            let message = rig.arc_seal(&mail(), "forwarder.test", results).await;
            assert_eq!(rig.deliver_to_support(&message).await.code(), 550, "{results}");
        }

        let passes = "dmarc=pass header.from=sender.test";
        let two_names = mail_with("From: b@other.test\r\n");
        let message = rig.arc_seal(&two_names, "forwarder.test", passes).await;
        assert_eq!(rig.deliver_to_support(&message).await.code(), 550);
        let once = rig.arc_seal(&mail(), "forwarder.test", passes).await;
        let sealed_again = rig.arc_seal(&once, "second.test", passes).await;
        assert_eq!(rig.deliver_to_support(&sealed_again).await.code(), 550);
    }

    async fn a_broken_or_endless_arc_chain_is_a_failure(store) {
        let rig = InboundRig::start(store).await;
        let sets = |count: usize| -> String {
            let set = |number: usize| {
                let status = if number == 1 { "none" } else { "pass" };
                format!(
                    "ARC-Seal: i={number}; a=rsa-sha256; cv={status}; d=hop{number}.test; s=s; t=1; b=YWJj\r\n\
                     ARC-Message-Signature: i={number}; a=rsa-sha256; c=relaxed/relaxed; d=hop{number}.test; s=s; \
                     h=from; bh=YWJj; b=YWJj\r\n\
                     ARC-Authentication-Results: i={number}; hop{number}.test; spf=pass\r\n"
                )
            };
            (1..=count).map(set).collect()
        };
        for (count, is_too_long) in [(1, false), (11, true)] {
            let recipient = if is_too_long { ANYONE } else { SUPPORT };
            assert_eq!(rig.deliver(SENDER, recipient, &format!("{}{}", sets(count), mail())).await.code(), 250);
            let received =
                if is_too_long { rig.received_by_globex().await } else { rig.received_by_acme().await };
            assert_eq!(received.auth.arc, InboundVerdict::Fail);
            let headers = rig.headers_of(&received).await;
            assert!(headers.contains("arc=fail"), "{headers}");
            assert_eq!(headers.contains("too_long"), is_too_long, "{headers}");
        }
    }

    async fn spf_is_not_checked_for_an_internal_client(store) {
        let rig = InboundRig::start(store).await;
        rig.dns.txt("sender.test", "v=spf1 ip4:10.1.2.3 -all");
        let door = rig.door_for("10.1.2.3");
        let mut client = door.connect("mail.sender.test").await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!((received.auth.spf, received.auth.spf_helo), (InboundVerdict::None, InboundVerdict::None));
        assert_eq!(rig.dns.query_count_of("sender.test", RecordType::TXT), 0);
    }

    async fn spf_is_checked_for_an_internal_client_when_asked(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:CheckSpfForInternalClients", "true")]).await;
        rig.dns.txt("sender.test", "v=spf1 ip4:10.1.2.3 -all");
        let door = rig.door_for("10.1.2.3");
        let mut client = door.connect("mail.sender.test").await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        assert_eq!(rig.received_by_acme().await.auth.spf, InboundVerdict::Pass);
    }
}
