use eggmail_server::inbound::header_analysis::HeaderAnalysis;
use eggmail_storage::records::{InboundDmarcAction, InboundVerdict};

use crate::inbound_headers::analyze;
use crate::inbound_rig::{InboundRig, SUPPORT, is_answered, mail_from};

fn analysis_of(from: &str) -> HeaderAnalysis {
    analyze(&format!("From: {from}\r\nSubject: x\r\n\r\nbody\r\n"))
}

#[test]
fn a_from_that_other_readers_take_for_another_identity_is_unusable() {
    let ambiguous = [
        "ceo@victim.test <x@evil.test>",
        "ceo@victim.test <x@evil.test",
        "ceo@victim.test\t<x@evil.test>",
        "ceo@victim.test<x@evil.test>",
        "'ceo@victim.test' <x@evil.test>",
        "a@b.example <d@e.example>",
        "x@evil.test <ceo@victim.test>",
        "x@evil.test<ceo@victim.test>",
        "<ceo@victim.test> <x@evil.test>",
        "<ceo@victim.test><x@evil.test>",
        "Bob <ceo@victim.test>x@evil.test",
        "x <ceo@victim.test> <y@z.example>",
        "=?utf-8?q?Bob_<x@evil.test>?= <ceo@victim.test>",
        "x@evil.test@victim.test",
        "ceo@victim.test@evil.test",
        "ceo@@victim.test",
        "<ceo@victim.test>,x@evil.test<ceo@victim.test>",
        "Bob <x@evil.test>@victim.test",
        ":<x@evil.test>,ceo@victim.test<",
        "\"Bob <ceo@victim.test>",
        "Bob\" <ceo@victim.test>",
        "x@evil.test\":,@ceo@victim.test",
        "ceo@victim.test (comment",
        "@evil.test:ceo@victim.test",
        "ceo\\@victim.test <x@evil.test>",
        "ceo\\@victim.test<x@evil.test>",
        "Bob ceo\\@victim.test <x@evil.test>",
        "x\\@evil.test <ceo@victim.test>",
        "<ceo\\@victim.test x@evil.test>",
        "a\\@b@victim.test",
        "<@evil.test,ceo@victim.test:x@evil.test>",
        "Bob <@evil.test,ceo@victim.test:x@evil.test>",
        "<@evil.test ceo@victim.test:x@evil.test>",
        "<@evil.test,@ceo@victim.test:x@evil.test>",
        "<@evil.test,(c)ceo@victim.test:x@evil.test>",
        "ceo@victim.test x@evil.test",
        "ceo@victim.test <a@b@evil.test>",
        "MAILER-DAEMON",
        "<>",
        "ceo@victim.test <x",
        "x@evil.test, victim@bank..test",
        "a@b@",
        "ceo (at) victim.test",
        "undisclosed-recipients:;",
        "",
    ];
    for from in ambiguous {
        assert!(!analysis_of(from).has_usable_from(), "{from}: {:?}", analysis_of(from).from_domains);
    }
}

#[test]
fn a_from_every_reader_understands_the_same_way_names_the_domains_to_check() {
    let cases: [(&str, &[&str]); 30] = [
        ("ceo@victim.test", &["victim.test"]),
        ("Bob <ceo@victim.test>", &["victim.test"]),
        ("\"ceo@victim.test\" <x@evil.test>", &["evil.test"]),
        ("\"ceo@victim.test\"<x@evil.test>", &["evil.test"]),
        ("Bob (ceo@victim.test) <x@evil.test>", &["evil.test"]),
        ("x@evil.test (ceo@victim.test)", &["evil.test"]),
        ("Bob <ceo@victim.test> (x@evil.test)", &["victim.test"]),
        ("Bob \"<x@evil.test>\" <ceo@victim.test>", &["victim.test"]),
        ("=?utf-8?q?ceo=40victim.test?= <x@evil.test>", &["evil.test"]),
        ("=?utf-8?q?Bob?= <ceo@victim.test>", &["victim.test"]),
        ("=?utf-8?b?Qm9iIDx4QGV2aWwudGVzdD4=?= <ceo@victim.test>", &["victim.test"]),
        ("Doe, John <ceo@victim.test>", &["victim.test"]),
        ("\"Doe, John\" <ceo@victim.test>", &["victim.test"]),
        ("Group: ceo@victim.test, x@evil.test;", &["victim.test", "evil.test"]),
        ("ceo@victim.test, x@evil.test", &["victim.test", "evil.test"]),
        ("<@evil.test,@evil2.test:ceo@victim.test>", &["victim.test"]),
        ("< @evil.test , (c) @evil2.test : ceo@victim.test>", &["victim.test"]),
        ("<@[192.0.2.1]:ceo@victim.test>", &["victim.test"]),
        ("<@[IPv6:2001:db8::1]:ceo@victim.test>", &["victim.test"]),
        ("\"a@b\"@victim.test", &["victim.test"]),
        ("\"a\\@b\"@victim.test", &["victim.test"]),
        ("Bob (x\\@evil.test) <ceo@victim.test>", &["victim.test"]),
        ("ceo(comment)@victim.test", &["victim.test"]),
        ("ceo@(comment)victim.test", &["victim.test"]),
        ("ceo @ victim.test", &["victim.test"]),
        ("ceo@VICTIM.test.", &["victim.test"]),
        ("ceo@bücher.example", &["xn--bcher-kva.example"]),
        ("john.@victim.test", &["victim.test"]),
        ("jo..hn@victim.test", &["victim.test"]),
        ("<a@evil.test> (x@victim.test)", &["evil.test"]),
    ];
    for (from, domains) in cases {
        let analysis = analysis_of(from);
        assert!(analysis.has_usable_from(), "{from}");
        assert_eq!(analysis.from_domains, domains, "{from}");
    }
}

#[test]
fn one_domain_written_twice_is_one_identity() {
    let cases = [
        "john@example.test <john@example.test>",
        "john@example.test <john@EXAMPLE.test>",
        "john@example.test <john@example.test.>",
        "jo..hn@example.test",
        "john.@example.test",
        "a@example.test@example.test",
        "<a@example.test@example.test>",
    ];
    for from in cases {
        let analysis = analysis_of(from);
        assert!(analysis.has_usable_from(), "{from}");
        assert_eq!(analysis.from_domains, ["example.test"], "{from}");
    }
}

on_both_stores! {
    async fn a_from_that_hides_a_second_domain_is_refused_where_the_domain_rejects(store) {
        let rig = InboundRig::start(store).await;
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Reject).await;
        rig.publish_spf("evil.test", true);
        rig.publish_dmarc("evil.test", "none");
        rig.publish_dmarc("victim.test", "reject");
        let hidden = [
            "ceo@victim.test <x@evil.test",
            "ceo@victim.test <x@evil.test>",
            "=?utf-8?q?Bob_<x@evil.test>?= <ceo@victim.test>",
            "x@evil.test <ceo@victim.test>",
            "ceo\\@victim.test <x@evil.test>",
            "<@evil.test,ceo@victim.test:x@evil.test>",
            "ceo@victim.test x@evil.test",
            "ceo@victim.test\r\n x@evil.test",
        ];
        for from in hidden {
            let message = rig.dkim_sign(&mail_from(from), "evil.test", "s1");
            let reply = rig.deliver("x@evil.test", SUPPORT, &message).await;
            is_answered(&reply, 554, "5.6.0");
            assert!(reply.to_string().contains("No usable From address"), "{from}: {reply}");
        }

        let reply = rig.deliver("x@evil.test", SUPPORT, &mail_from("ceo@victim.test, x..y@evil.test")).await;
        is_answered(&reply, 550, "5.7.1");
        assert!(rig.has_received_nothing().await);
    }

    async fn an_ambiguous_from_never_gets_the_pass_of_the_domain_behind_it(store) {
        let rig = InboundRig::start(store).await;
        rig.publish_spf("evil.test", true);
        rig.publish_dmarc("evil.test", "none");
        let message = rig.dkim_sign(&mail_from("ceo@victim.test <x@evil.test"), "evil.test", "s1");
        assert_eq!(rig.deliver("x@evil.test", SUPPORT, &message).await.code(), 250);
        let received = rig.received_by_acme().await;
        let auth = &received.auth;
        let verdicts = (auth.spf, auth.dkim, auth.dmarc);
        assert_eq!(verdicts, (InboundVerdict::Pass, InboundVerdict::Pass, InboundVerdict::PermError));
        let headers = rig.headers_of(&received).await;
        assert!(headers.contains("dmarc=permerror") && !headers.contains("dmarc=pass"), "{headers}");
    }

    async fn a_domain_in_a_quoted_part_or_a_comment_is_not_the_senders(store) {
        let rig = InboundRig::start(store).await;
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Reject).await;
        rig.publish_dmarc("victim.test", "reject");
        for from in ["\"a@victim.test\"@evil.test", "<a@evil.test> (x@victim.test)"] {
            assert_eq!(rig.deliver("x@evil.test", SUPPORT, &mail_from(from)).await.code(), 250, "{from}");
        }

        for received in rig.store.received(&rig.acme).await {
            assert_eq!(received.auth.dmarc, InboundVerdict::None);
        }
    }

    async fn a_sender_that_repeats_its_address_as_its_name_is_checked_for_it(store) {
        let rig = InboundRig::start(store).await;
        rig.act_on_dmarc(&rig.example_org, InboundDmarcAction::Reject).await;
        rig.publish_spf("sender.test", true);
        rig.publish_dmarc("sender.test", "reject");
        let message = mail_from("bob@sender.test <bob@sender.test>");
        assert_eq!(rig.deliver_to_support(&message).await.code(), 250);
        assert_eq!(rig.received_by_acme().await.auth.dmarc, InboundVerdict::Pass);
    }
}
