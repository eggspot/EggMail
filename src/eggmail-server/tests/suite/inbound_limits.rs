use std::net::IpAddr;
use std::time::Duration;

use eggmail_dns::RecordType;
use eggmail_storage::records::{InboundDmarcAction, InboundDmarcDisposition, InboundVerdict};

use crate::inbound_rig::{ANYONE, InboundRig, InboundSetup, SENDER, SUPPORT, is_answered, mail, mail_from, mail_of};
use crate::intake_rig::{say, send};
use crate::stores::MINUTE;

const MAX_QUERIES: usize = 300;
const LISTING: &str = "9.113.0.203.bl.example";
const SMALL_MESSAGES: [(&str, &str); 1] = [("Inbound:MaxMessageSize", "10000")];
const SMALL_TRANSACTIONS: [(&str, &str); 2] =
    [("Inbound:MaxMessageSize", "1900000"), ("Inbound:MaxTransactionBytes", "2000000")];
const REJECTS_LISTED: [(&str, &str); 2] = [("Inbound:Dnsbl:Zones:0", "bl.example"), ("Inbound:Dnsbl:Action", "Reject")];

fn ip(address: &str) -> IpAddr {
    address.parse().expect("an IP address")
}

fn message_of(total: usize) -> String {
    let headers = "Subject: s\r\nFrom: bob@sender.test\r\n\r\n";
    format!("{headers}{}\r\n", "x".repeat(total - headers.len() - 2))
}

on_both_stores! {
    async fn a_declared_size_is_checked_before_the_message_is_sent(store) {
        let rig = InboundRig::start_with_settings(store, &SMALL_MESSAGES).await;
        rig.store.receive_at(&rig.example_org, |settings| settings.max_message_bytes = Some(4000)).await;
        rig.refresh().await;
        let mut client = rig.connect().await;
        is_answered(&client.command("MAIL FROM:<bob@sender.test> SIZE=20000", 552).await, 552, "5.3.4");
        client.command("MAIL FROM:<bob@sender.test> SIZE=6000", 250).await;
        is_answered(&client.command("RCPT TO:<support@example.org>", 552).await, 552, "5.3.4");
        client.command("RCPT TO:<anyone@example.net>", 250).await;
        client.command("DATA", 354).await;
        assert_eq!(say(&mut client, &format!("{}.", mail_of(5000))).await.code(), 250);
        assert!(rig.store.received(&rig.acme).await.is_empty());
        rig.received_by_globex().await;
    }

    async fn the_lowest_limit_of_the_recipients_counts_for_all_of_them(store) {
        let rig = InboundRig::start_with_settings(store, &SMALL_MESSAGES).await;
        rig.store.receive_at(&rig.example_org, |settings| settings.max_message_bytes = Some(4000)).await;
        rig.refresh().await;
        let mut client = rig.connect().await;
        is_answered(&send(&mut client, SENDER, &[ANYONE, SUPPORT], &mail_of(5000)).await, 552, "5.3.4");
        assert!(rig.has_received_nothing().await);
        assert_eq!(send(&mut client, SENDER, &[ANYONE, SUPPORT], &mail_of(1000)).await.code(), 250);
        rig.received_by_acme().await;
        rig.received_by_globex().await;
    }

    async fn a_domain_cannot_allow_more_than_the_server(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:MaxMessageSize", "3000")]).await;
        rig.store.receive_at(&rig.example_org, |settings| settings.max_message_bytes = Some(100_000)).await;
        rig.refresh().await;
        assert_eq!(rig.deliver_to_support(&mail_of(4000)).await.code(), 552);
    }

    async fn a_message_may_be_exactly_as_large_as_the_limit(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:MaxMessageSize", "2000")]).await;
        assert_eq!(rig.deliver_to_support(&message_of(2000)).await.code(), 250);
        assert_eq!(rig.deliver_to_support(&message_of(2001)).await.code(), 552);
        let mut client = rig.connect().await;
        client.command("MAIL FROM:<bob@sender.test> SIZE=2000", 250).await;
        client.command("RCPT TO:<support@example.org>", 250).await;
        client.send(&format!("BDAT 2001 LAST\r\n{}", message_of(2001))).await;
        client.expect(552).await;
        rig.received_by_acme().await;
    }

    async fn the_default_settings_take_a_message_of_the_advertised_size(store) {
        let rig = InboundRig::start(store).await;
        let mebibytes = |count: usize| message_of(count * 1024 * 1024);
        assert_eq!(rig.deliver_to_support(&mebibytes(24)).await.code(), 250);
        assert_eq!(rig.deliver_to_support(&mebibytes(26)).await.code(), 552);
        rig.received_by_acme().await;
    }

    async fn one_recipient_too_many_leaves_the_others_alone(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:MaxRecipients", "2")]).await;
        let mut client = rig.connect().await;
        client.begin_message(SENDER, &[SUPPORT, ANYONE]).await;
        is_answered(&client.command("RCPT TO:<other@example.net>", 452).await, 452, "4.5.3");
        client.command("DATA", 354).await;
        assert_eq!(say(&mut client, &format!("{}.", mail())).await.code(), 250);
        rig.received_by_acme().await;
        rig.received_by_globex().await;
    }

    async fn the_copies_of_a_message_count_against_the_transaction_limit(store) {
        let rig = InboundRig::start_with_settings(store, &SMALL_TRANSACTIONS).await;
        let mut declared = rig.connect().await;
        declared.command("MAIL FROM:<bob@sender.test> SIZE=1000000", 250).await;
        declared.command("RCPT TO:<support@example.org>", 250).await;
        declared.command("RCPT TO:<anyone@example.net>", 250).await;
        let refused = declared.command("RCPT TO:<other@example.net>", 452).await;
        is_answered(&refused, 452, "4.5.3");
        assert!(refused.to_string().contains("Too many recipients for this size"), "{refused}");

        let mut undeclared = rig.connect().await;
        undeclared.command("MAIL FROM:<bob@sender.test>", 250).await;
        undeclared.command("RCPT TO:<support@example.org>", 250).await;
        undeclared.command("RCPT TO:<anyone@example.net>", 452).await;

        let mut lying = rig.connect().await;
        lying.command("MAIL FROM:<bob@sender.test> SIZE=100", 250).await;
        lying.command("RCPT TO:<support@example.org>", 250).await;
        lying.command("RCPT TO:<anyone@example.net>", 250).await;
        lying.command("DATA", 354).await;
        is_answered(&say(&mut lying, &format!("{}.", mail_of(1_500_000))).await, 452, "4.5.3");
        assert!(rig.has_received_nothing().await);
    }

    async fn copies_that_do_not_fit_in_memory_are_refused_for_now(store) {
        let setup = InboundSetup { max_memory: Some(700_000), ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        let mut client = rig.connect().await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &message_of(50_000)).await.code(), 250);
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &message_of(400_000)).await.code(), 452);
        rig.received_by_acme().await;
        let mut next = rig.connect().await;
        assert_eq!(send(&mut next, SENDER, &[SUPPORT], &message_of(1000)).await.code(), 250);
    }

    async fn a_domain_receives_a_limited_number_of_messages_a_minute(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:MaxMessagesPerMinute", "3")]).await;
        let mut client = rig.connect().await;
        for _ in 0..3 {
            assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        }

        is_answered(&send(&mut client, SENDER, &[SUPPORT], &mail()).await, 450, "4.7.1");
        assert_eq!(send(&mut client, SENDER, &[ANYONE], &mail()).await.code(), 250);
        rig.store.pass(MINUTE);
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
    }

    async fn a_client_sends_a_limited_number_of_messages_a_minute(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:MaxMessagesPerMinutePerRemote", "2")]).await;
        let messages = [
            ("203.0.113.9", 250),
            ("::ffff:203.0.113.9", 250),
            ("203.0.113.9", 450),
            ("203.0.113.10", 250),
            ("2001:db8:1:2::1", 250),
            ("2001:db8:1:2:ffff::7", 250),
            ("2001:db8:1:2:abcd::9", 450),
            ("2001:db8:1:3::1", 250),
        ];
        for (address, code) in messages {
            let door = rig.door_for(address);
            let mut client = door.connect("mail.sender.test").await;
            assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), code, "{address}");
        }
    }

    async fn a_message_is_not_read_while_nobody_can_check_it(store) {
        let one_slot = [
            ("Inbound:Verification:MaxConcurrency", "1"),
            ("Inbound:Verification:MaxConcurrencyPerRemote", "1"),
        ];
        let rig = InboundRig::start_with_settings(store, &one_slot).await;
        let held = rig.door.receiver.slots().try_acquire(ip("198.51.100.50")).expect("a free slot");
        let mut client = rig.connect().await;
        client.begin_message(SENDER, &[SUPPORT]).await;
        let reply = client.command("DATA", 451).await;
        is_answered(&reply, 451, "4.7.0");
        assert!(reply.to_string().contains("Server busy"), "{reply}");
        drop(held);
        client.command("RSET", 250).await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
    }

    async fn one_network_cannot_keep_the_others_from_being_checked(store) {
        let one_each = [("Inbound:Verification:MaxConcurrencyPerRemote", "1")];
        let rig = InboundRig::start_with_settings(store, &one_each).await;
        let other = rig.door_for("198.51.100.4");
        for door in [&rig.door, &other] {
            let slot = door.receiver.slots().try_acquire(ip("203.0.113.77"));
            let mut client = door.connect("mail.sender.test").await;
            client.begin_message(SENDER, &[SUPPORT]).await;
            let is_same_network = std::ptr::eq(door, &rig.door);
            client.command("DATA", if is_same_network { 451 } else { 354 }).await;
            drop(slot);
        }
    }

    async fn a_slow_sender_keeps_nobody_from_being_checked(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        client.begin_message(SENDER, &[SUPPORT]).await;
        client.command("DATA", 354).await;
        client.send("Subject: slow\r\n\r\nhalf a body").await;
        assert_eq!(rig.door.receiver.slots().in_use(), 0);
        assert_eq!(say(&mut client, "\r\n.").await.code(), 250);
        assert_eq!(rig.door.receiver.slots().in_use(), 0);
    }

    async fn a_full_domain_receives_again_when_space_is_freed(store) {
        let rig = InboundRig::start(store).await;
        rig.store.receive_at(&rig.example_org, |settings| settings.max_stored_bytes = Some(1024 * 1024)).await;
        rig.refresh().await;
        let mut client = rig.connect().await;
        for _ in 0..2 {
            assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail_of(700_000)).await.code(), 250);
        }

        rig.store.pass(Duration::from_secs(6));
        is_answered(&send(&mut client, SENDER, &[SUPPORT], &mail()).await, 452, "4.2.2");
        assert_eq!(send(&mut client, SENDER, &[ANYONE], &mail()).await.code(), 250);
        for received in rig.store.received(&rig.acme).await {
            assert!(rig.store.inbound.delete(rig.acme.id, received.id).await.expect("the message is deleted"));
        }

        rig.store.pass(Duration::from_secs(6));
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
    }

    async fn the_domains_of_a_tenant_share_its_space(store) {
        let rig = InboundRig::start_with_settings(store, &[("Inbound:MaxStoredBytesPerTenant", "1048576")]).await;
        let mut client = rig.connect().await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail_of(1_100_000)).await.code(), 250);
        rig.store.pass(Duration::from_secs(6));
        is_answered(&send(&mut client, SENDER, &["old@example.org"], &mail()).await, 452, "4.2.2");
        assert_eq!(send(&mut client, SENDER, &[ANYONE], &mail()).await.code(), 250);
    }

    async fn a_listed_client_is_refused_except_for_its_bounces(store) {
        let rig = InboundRig::start_with_settings(store, &REJECTS_LISTED).await;
        rig.dns.address(LISTING, "127.0.0.2");
        let mut client = rig.connect().await;
        client.begin_message(SENDER, &[&rig.bounce_address()]).await;
        client.command("RSET", 250).await;
        assert_eq!(rig.dns.query_count_of(LISTING, RecordType::A), 0);

        client.command("MAIL FROM:<bob@sender.test>", 250).await;
        for recipient in [SUPPORT, ANYONE] {
            let reply = client.command(&format!("RCPT TO:<{recipient}>"), 554).await;
            is_answered(&reply, 554, "5.7.1");
            assert!(reply.to_string().contains("Listed by bl.example"), "{reply}");
        }

        assert_eq!(rig.dns.query_count_of(LISTING, RecordType::A), 1);
    }

    async fn a_listing_can_be_noted_instead(store) {
        let zones = [("Inbound:Dnsbl:Zones:0", "bl.example"), ("Inbound:Dnsbl:Zones:1", "other.example")];
        let rig = InboundRig::start_with_settings(store, &zones).await;
        rig.dns.address("9.113.0.203.other.example", "127.0.0.4");
        assert_eq!(rig.deliver_to_support(&mail()).await.code(), 250);
        let headers = rig.headers_of(&rig.received_by_acme().await).await;
        assert!(headers.contains("X-EggMail-Reputation: dnsbl=other.example\r\n"), "{headers}");
    }

    async fn an_unusable_blocklist_answer_is_not_a_listing(store) {
        let zones = [
            ("Inbound:Dnsbl:Action", "Reject"),
            ("Inbound:Dnsbl:Zones:0", "over-quota.example"),
            ("Inbound:Dnsbl:Zones:1", "broken.example"),
            ("Inbound:Dnsbl:Zones:2", "clean.example"),
            ("Inbound:Dnsbl:Zones:3", "parked.example"),
        ];
        let rig = InboundRig::start_with_settings(store, &zones).await;
        rig.dns.address("9.113.0.203.over-quota.example", "127.255.255.254");
        rig.dns.fail("9.113.0.203.broken.example", RecordType::A);
        rig.dns.address("9.113.0.203.parked.example", "10.0.0.1");
        assert_eq!(rig.deliver_to_support(&mail()).await.code(), 250);
    }

    async fn an_internal_client_is_not_looked_up_in_a_blocklist(store) {
        let rig = InboundRig::start_with_settings(store, &REJECTS_LISTED).await;
        rig.dns.address("3.2.1.10.bl.example", "127.0.0.2");
        let door = rig.door_for("10.1.2.3");
        let mut client = door.connect("mail.sender.test").await;
        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        assert_eq!(rig.dns.query_count_of("3.2.1.10.bl.example", RecordType::A), 0);
    }

    async fn guessing_addresses_ends_the_session(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        client.command("MAIL FROM:<bob@sender.test>", 250).await;
        let mut answers = Vec::new();
        while answers.last() != Some(&421) && answers.len() < 12 {
            let guess = format!("RCPT TO:<user{}@nowhere.example>", answers.len());
            answers.push(say(&mut client, &guess).await.code());
        }

        assert_eq!(answers.last(), Some(&421), "{answers:?}");
        client.expect_close().await;
    }

    async fn a_hostile_spf_record_has_a_price_limit(store) {
        let rig = InboundRig::start(store).await;
        publish_costly_spf(&rig, &["sender.test", "mail.sender.test", "attacker.test"]);
        assert_eq!(rig.deliver_to_support(&mail()).await.code(), 250);
        assert!(rig.dns.query_count() <= MAX_QUERIES, "{} lookups", rig.dns.query_count());
        let received = rig.received_by_acme().await;
        assert_ne!(received.auth.spf, InboundVerdict::Pass);

        rig.publish_dmarc("victim.test", "reject");
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Flag).await;
        let message = mail_from("ceo@victim.test");
        assert_eq!(rig.deliver("x@attacker.test", SUPPORT, &message).await.code(), 250);
        let received = rig.store.received(&rig.acme).await;
        let forged = received.iter().find(|message| message.envelope_from == "x@attacker.test").expect("received");
        assert_eq!(forged.disposition, InboundDmarcDisposition::Flagged);
    }
}

fn publish_costly_spf(rig: &InboundRig, domains: &[&str]) {
    let hosts: Vec<String> = (0..10).map(|number| format!("m{number}.test")).collect();
    for host in &hosts {
        for number in 0..10 {
            let exchange = format!("h{number}.{host}");
            rig.dns.mx(host, 10, &exchange).address(&exchange, "192.0.2.1");
        }
    }

    let mechanisms: Vec<String> = hosts.iter().map(|host| format!("mx:{host}")).collect();
    for domain in domains {
        rig.dns.txt(domain, &format!("v=spf1 {} -all", mechanisms.join(" ")));
    }
}
