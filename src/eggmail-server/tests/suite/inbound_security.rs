use eggmail_dsn::ForwardHopMarker;
use eggmail_smtp_protocol::{Capabilities, Reply};
use eggmail_storage::records::{InboundDmarcAction, InboundVerdict};
use eggmail_testkit::RawSmtpClient;

use crate::inbound_rig::{
    ANYONE, InboundRig, InboundSetup, Mail, SENDER, SUPPORT, is_answered, mail, mail_from, mail_with,
};
use crate::intake_rig::{BOUNCE_DOMAIN, delivery_status, say, send};
use crate::stores::{DAY, only};

const DAEMON: &str = "MAILER-DAEMON@remote.example";
const GONE: &str = "gone@dest.example";

impl InboundRig {
    async fn has_queued_nothing(&self) -> bool {
        self.store.claim_deliveries().await.is_empty()
    }

    fn rewritten_sender(&self) -> String {
        self.rewriter.local_part("sender.test", "bob", self.store.now())
    }

    async fn begin_data(&self) -> RawSmtpClient {
        let mut client = self.connect().await;
        client.begin_message(SENDER, &[SUPPORT]).await;
        client.command("DATA", 354).await;
        client
    }
}

async fn begin_from(client: &mut RawSmtpClient, sender: &str) {
    client.command("RSET", 250).await;
    client.command(&format!("MAIL FROM:<{sender}>"), 250).await;
}

async fn ask_for(client: &mut RawSmtpClient, recipient: &str) -> Reply {
    say(client, &format!("RCPT TO:<{recipient}>")).await
}

on_both_stores! {
    async fn nobody_can_sign_in_on_the_inbound_listener(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.door.connect_silently().await;
        let capabilities: Capabilities = client.ehlo().await;
        assert!(capabilities.auth_mechanisms.is_empty(), "{capabilities:?}");
        client.command("AUTH PLAIN AGFjbWUtdXNlcgBzM2NyZXQ=", 502).await;
        client.command("MAIL FROM:<bob@sender.test>", 250).await;
        client.command("RCPT TO:<anyone@gmail.com>", 550).await;
    }

    async fn mail_is_never_passed_on_to_another_server(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        client.begin_message(SENDER, &[SUPPORT]).await;
        is_answered(&ask_for(&mut client, "victim@gmail.com").await, 550, "5.7.1");
        client.command("DATA", 354).await;
        assert_eq!(say(&mut client, &format!("{}.", mail())).await.code(), 250);
        assert_eq!(rig.received_by_acme().await.envelope_to, SUPPORT);
        assert!(rig.has_queued_nothing().await);
    }

    async fn a_sender_that_claims_a_domain_of_ours_is_a_stranger(store) {
        let rig = InboundRig::start(store).await;
        rig.publish_spf("example.org", false);
        let reply = rig.deliver("ceo@example.org", SUPPORT, &mail_from("ceo@example.org")).await;
        assert_eq!(reply.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!(received.auth.spf, InboundVerdict::Fail);
        assert!(rig.headers_of(&received).await.contains("spf=fail"));
        assert_eq!(rig.deliver("ceo@example.org", "someone@gmail.com", &mail()).await.code(), 550);
        assert!(rig.has_queued_nothing().await);
    }

    async fn a_refusal_creates_no_message_of_any_kind(store) {
        let rig = InboundRig::start(store).await;
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Reject).await;
        rig.publish_spf("sender.test", false);
        rig.publish_dmarc("sender.test", "reject");
        let refused = [
            ("nobody@example.org", 550),
            ("x@gmail.com", 550),
            ("x@pending.example", 450),
            (SUPPORT, 550),
        ];
        for (recipient, code) in refused {
            assert_eq!(rig.deliver(SENDER, recipient, &mail()).await.code(), code, "{recipient}");
        }

        assert!(rig.has_received_nothing().await && rig.has_queued_nothing().await);
    }

    async fn a_report_to_a_signed_address_is_acted_on_whatever_its_sender_publishes(store) {
        let rig = InboundRig::start(store).await;
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Reject).await;
        rig.publish_dmarc("remote.example", "reject");
        for (sender, recipient) in [("", "gone1@dest.example"), (DAEMON, "gone2@dest.example")] {
            let address = rig.bounce_address();
            let report = delivery_status(&address, recipient, Some("<orig@egg.test>"));
            assert_eq!(rig.deliver(sender, &address, &report).await.code(), 250, "{sender}");
            assert!(rig.store.is_suppressed(&rig.acme, recipient).await, "{sender}");
        }

        assert!(rig.has_received_nothing().await);
    }

    async fn only_real_addresses_exist_in_the_bounce_domains(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        client.begin_message("", &[&rig.bounce_address_at("bounce.dedicated.example")]).await;
        begin_from(&mut client, SENDER).await;
        for name in ["postmaster", "Abuse"] {
            assert_eq!(ask_for(&mut client, &format!("{name}@{BOUNCE_DOMAIN}")).await.code(), 250, "{name}");
        }

        let unknown = [
            "b+invalidtoken@bounces.egg.test",
            "anyone@bounces.egg.test",
            "support@bounces.egg.test",
            "postmaster@bounce.dedicated.example",
            "b+invalidtoken@bounce.dedicated.example",
            "anyone@bounce.dedicated.example",
        ];
        for recipient in unknown {
            let reply = ask_for(&mut client, recipient).await;
            is_answered(&reply, 550, "5.1.1");
            assert!(reply.to_string().contains("No such user here"), "{recipient}: {reply}");
        }

        let elsewhere = rig.bounce_address_at("bounce.registered-only.example");
        is_answered(&ask_for(&mut client, &elsewhere).await, 550, "5.7.1");
    }

    async fn without_a_bounce_domain_there_are_no_bounce_addresses(store) {
        let setup = InboundSetup { has_no_bounce_domain: true, ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        is_answered(&rig.deliver("", &rig.bounce_address(), &mail()).await, 550, "5.7.1");
    }

    async fn one_transaction_takes_one_kind_of_recipient(store) {
        let rig = InboundRig::start(store).await;
        let (bounce, rewritten) = (rig.bounce_address(), format!("{}@example.org", rig.rewritten_sender()));
        let recipients = [bounce.as_str(), &rewritten, SUPPORT];
        let mut client = rig.connect().await;
        for first in recipients {
            begin_from(&mut client, "").await;
            assert_eq!(ask_for(&mut client, first).await.code(), 250, "{first}");
            for other in recipients.into_iter().filter(|recipient| *recipient != first) {
                is_answered(&ask_for(&mut client, other).await, 452, "4.5.3");
            }
        }

        client.command("DATA", 354).await;
        assert_eq!(say(&mut client, &format!("{}.", mail())).await.code(), 250);
        rig.received_by_acme().await;
        let report = delivery_status(&bounce, GONE, None);
        assert_eq!(send(&mut client, "", &[&bounce], &report).await.code(), 250);
        assert!(rig.store.is_suppressed(&rig.acme, GONE).await);
    }

    async fn a_bounce_to_a_rewritten_sender_ends_here(store) {
        let rig = InboundRig::start(store).await;
        let address = format!("{}@example.org", rig.rewritten_sender());
        assert_eq!(rig.deliver("", &address, &mail_from("MAILER-DAEMON@elsewhere.test")).await.code(), 250);
        assert!(rig.has_received_nothing().await && rig.has_queued_nothing().await);
    }

    async fn a_rewritten_sender_must_be_genuine_recent_and_written_to_by_nobody(store) {
        let rig = InboundRig::start(store).await;
        let genuine = rig.rewritten_sender();
        let wrong_letter = if genuine.as_bytes()[5] == b'a' { "b" } else { "a" };
        let forged = format!("{}{wrong_letter}{}", &genuine[..5], &genuine[6..]);
        let stale = rig.rewriter.local_part("sender.test", "bob", rig.store.now() - 40 * DAY);
        let refused = [
            ("", format!("{forged}@example.org")),
            ("", format!("{stale}@example.org")),
            ("", "SRS1=abcdefgh=example.org==abcdefgh=ab=sender.test=bob@example.org".to_owned()),
            ("", "srs0=@example.org".to_owned()),
            (SENDER, format!("{genuine}@example.org")),
            ("", format!("{forged}@example.net")),
        ];
        for (sender, recipient) in refused {
            is_answered(&rig.deliver(sender, &recipient, &mail()).await, 550, "5.1.1");
        }

        let elsewhere = format!("{genuine}@registered-only.example");
        is_answered(&rig.deliver("", &elsewhere, &mail()).await, 550, "5.7.1");
    }

    async fn a_large_report_is_read_from_its_beginning(store) {
        let rig = InboundRig::start(store).await;
        let address = rig.bounce_address();
        let explanation = format!("Could not deliver.\r\n{}\r\n", "h".repeat(70_000));
        let original = format!("--BB\r\nContent-Type: message/rfc822\r\n\r\n{}\r\n--BB--\r\n", "o".repeat(3_000_000));
        let report = delivery_status(&address, GONE, None)
            .replace("Could not deliver.\r\n", &explanation)
            .replace("--BB--\r\n", &original);
        assert_eq!(rig.deliver("", &address, &report).await.code(), 250);
        assert!(rig.store.is_suppressed(&rig.acme, GONE).await);
    }

    async fn only_the_null_sender_may_send_a_large_report(store) {
        let rig = InboundRig::start(store).await;
        let address = rig.bounce_address();
        let large = format!("Subject: x\r\n\r\n{}\r\n", "x".repeat(1_500_000));
        let mut client = rig.connect().await;
        assert_eq!(send(&mut client, DAEMON, &[&address], &large).await.code(), 552);
        client.begin_message(DAEMON, &[&address]).await;
        client.send(&format!("BDAT {} LAST\r\n{large}", large.len())).await;
        client.expect(552).await;
        client.command("RSET", 250).await;
        assert_eq!(send(&mut client, "", &[&address], &large).await.code(), 250);
        assert_eq!(send(&mut client, DAEMON, &[&address], &large).await.code(), 552);
    }

    async fn a_bare_line_feed_ends_the_connection(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.begin_data().await;
        client.send("Subject: x\r\n\r\nline one\nMAIL FROM:<evil@sender.test>\r\n.\r\n").await;
        client.expect(500).await;
        client.expect_close().await;

        let mut chunked = rig.connect().await;
        chunked.begin_message(SENDER, &[SUPPORT]).await;
        let message = "Subject: x\r\n\r\nline\nbare\r\n";
        chunked.send(&format!("BDAT {} LAST\r\n{message}", message.len())).await;
        assert!(chunked.read_reply().await.is_none_or(|reply| reply.code() == 500));
        assert!(rig.has_received_nothing().await);
    }

    async fn a_disguised_end_of_message_smuggles_nothing(store) {
        let rig = InboundRig::start(store).await;
        let smuggled = "MAIL FROM:<evil@sender.test>\r\nRCPT TO:<x@example.org>\r\nDATA\r\nsmuggled\r\n.\r\n";
        let payloads = [
            format!("Subject: x\r\n\r\nbody\r\n.\n{smuggled}"),
            "Subject: x\r\n\r\nbody\r\n\r.\r\n".to_owned(),
            "Subject: x\r\n\r\nbody\r\n.\r\n\rsmuggled\r\n".to_owned(),
        ];
        for payload in payloads {
            let mut client = rig.begin_data().await;
            client.send(&payload).await;
            client.stop_sending().await;
            client.expect_close().await;
        }

        let received = rig.store.received(&rig.acme).await;
        assert!(received.len() <= 1, "{received:?}");
        assert!(received.iter().all(|message| message.envelope_from == SENDER));
        assert!(rig.has_queued_nothing().await);
    }

    async fn a_message_sent_in_chunks_is_received_like_any_other(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        client.begin_message(SENDER, &[SUPPORT]).await;
        let message = mail();
        client.send(&format!("BDAT {} LAST\r\n{message}", message.len())).await;
        client.expect(250).await;
        let raw = rig.store.received_raw(&rig.received_by_acme().await).await;
        assert!(raw.ends_with(&message), "{raw}");
    }

    async fn plain_text_sent_behind_starttls_is_never_a_command(store) {
        let setup = InboundSetup { offers_tls: true, ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        let mut client = rig.connect().await;
        client.send("STARTTLS\r\nMAIL FROM:<evil@sender.test>\r\n").await;
        client.expect_close().await;
        assert!(rig.has_received_nothing().await);
    }

    async fn encryption_is_offered_noted_and_not_required(store) {
        let setup = InboundSetup { offers_tls: true, ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        for is_encrypted in [false, true] {
            let mut client = rig.door.connect_silently().await;
            assert!(client.ehlo().await.start_tls);
            if is_encrypted {
                client.command("STARTTLS", 220).await;
                client.start_tls().await.expect("an encrypted connection");
                assert!(!client.ehlo().await.start_tls);
            }

            let subject = if is_encrypted { "encrypted" } else { "plain" };
            let message = Mail { subject, ..Mail::default() }.text();
            assert_eq!(send(&mut client, SENDER, &[SUPPORT], &message).await.code(), 250);
            let received = rig.store.received(&rig.acme).await.into_iter();
            let received = only(received.filter(|message| message.subject.as_deref() == Some(subject)).collect());
            assert_eq!(received.tls_used, is_encrypted);
            let headers = rig.headers_of(&received).await;
            assert_eq!(headers.contains("with ESMTPS "), is_encrypted, "{headers}");
        }
    }

    async fn odd_recipients_match_no_route_by_accident(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        client.command("MAIL FROM:<bob@sender.test>", 250).await;
        let odd = [
            "postmaster",
            "support",
            "support@",
            "@example.org",
            "support@example.org@gmail.com",
            "<support@example.org>",
            "support@[203.0.113.1]",
        ];
        for recipient in odd {
            assert_ne!(ask_for(&mut client, recipient).await.code(), 250, "{recipient}");
        }
    }

    async fn the_name_of_the_client_cannot_add_header_fields(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.door.connect_silently().await;
        client.command("EHLO evil(x);y<z>", 501).await;
        client.command("EHLO [IPv6:2001:db8::1]", 250).await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        let received = rig.received_by_acme().await;
        assert_eq!(received.helo.as_deref(), Some("[IPv6:2001:db8::1]"));
        let headers = rig.headers_of(&received).await;
        for name in ["Received:", "Authentication-Results:"] {
            assert_eq!(headers.split("\r\n").filter(|line| line.starts_with(name)).count(), 1, "{headers}");
        }
    }

    async fn names_like_ours_in_a_message_are_not_kept(store) {
        let rig = InboundRig::start(store).await;
        let forged = "X-EggMail-Dmarc: flagged\r\nX-EggMail-Reputation: dnsbl=clean.example\r\n\
            x-eggmail-whatever: 1\r\nX-Other: kept\r\n\
            Authentication-Results: mx.egg.test; dkim=pass header.d=sender.test; spf=pass\r\n\
            Authentication-Results: upstream.example; dkim=pass header.d=elsewhere.test\r\n";
        let message = mail_with(forged);
        assert_eq!(rig.deliver_to_support(&message).await.code(), 250);
        let headers = rig.headers_of(&rig.received_by_acme().await).await;
        assert!(!headers.to_lowercase().contains("x-eggmail"), "{headers}");
        assert!(headers.contains("X-Other: kept"), "{headers}");
        let lines = headers.split("\r\n").filter(|line| line.starts_with("Authentication-Results:"));
        let results: Vec<_> = lines.collect();
        assert_eq!(results.len(), 2, "{headers}");
        assert!(results[0].starts_with("Authentication-Results: mx.egg.test;"), "{headers}");
        assert!(results[1].starts_with("Authentication-Results: upstream.example;"), "{headers}");
        assert!(headers.contains("dkim=none"), "{headers}");
    }

    async fn malformed_headers_are_refused_with_a_reason(store) {
        let rig = InboundRig::start(store).await;
        let hop = "Received: from a.test by b.test; Fri, 16 Oct 2026 12:00:00 +0000\r\n";
        let hops = |count: usize| mail_with(&hop.repeat(count));
        let continued = "\t; dkim=pass header.d=bank.test\r\nFrom: bob@sender.test\r\n\r\nbody\r\n".to_owned();
        let too_many = mail_with(&"X-Filler: x\r\n".repeat(1100));
        let four_names = mail_with("From: a@one.test\r\nFrom: b@two.test\r\nFrom: c@three.test\r\n");
        let refused = [(continued, "5.6.0"), (too_many, "5.6.0"), (four_names, "5.6.0"), (hops(26), "5.4.6")];
        for (message, enhanced_code) in refused {
            is_answered(&rig.deliver_to_support(&message).await, 554, enhanced_code);
        }

        assert!(rig.has_received_nothing().await);
        assert_eq!(rig.deliver(SENDER, ANYONE, &hops(25)).await.code(), 250);
        rig.received_by_globex().await;
    }

    async fn a_genuine_hop_marker_survives(store) {
        let rig = InboundRig::start(store).await;
        let hash = ForwardHopMarker::body_hash(b"Hi there.\r\n");
        let marker = format!("X-EggMail-Hops: {}\r\n", rig.hop_marker.value(2, &hash));
        let message = mail_with(&format!("X-EggMail-Hops: 9; 0123456789abcdef\r\n{marker}"));
        assert_eq!(rig.deliver_to_support(&message).await.code(), 250);
        let headers = rig.headers_of(&rig.received_by_acme().await).await;
        let markers: Vec<_> = headers.split("\r\n").filter(|line| line.starts_with("X-EggMail-Hops")).collect();
        assert_eq!(markers, [marker.trim_end()]);
    }
}
