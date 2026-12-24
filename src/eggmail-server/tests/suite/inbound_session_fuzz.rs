use std::collections::HashMap;

use eggmail_core::LogLevel;
use eggmail_storage::records::InboundActionKind;
use eggmail_storage::rules::inbound_routing::{is_postmaster, match_route};
use eggmail_testkit::{Random, accelerated};

use crate::inbound_rig::{InboundRig, SENDER, SUPPORT, mail};
use crate::smtp_attempts::ask;

const SESSIONS: usize = 60;
const NO_LIMITS: [(&str, &str); 4] = [
    ("Inbound:MaxMessagesPerMinute", "1000000"),
    ("Inbound:MaxMessagesPerMinutePerRemote", "1000000"),
    ("Inbound:MaxRecipients", "5"),
    ("Smtp:MaxConnectionsPerIp", "1000"),
];
const RECIPIENTS: [&str; 28] = [
    "support@example.org",
    "SUPPORT@example.org",
    "billing-1@example.org",
    "old@example.org",
    "postmaster@example.org",
    "nobody@example.org",
    "anyone@example.net",
    "x@example.net",
    "victim@gmail.test",
    "support@example.org@gmail.test",
    "@example.org:victim@gmail.test",
    "victim%gmail.test@example.org",
    "\"support\"@example.org",
    "<support@example.org>",
    "support@[127.0.0.1]",
    "postmaster@bounces.egg.test",
    "abuse@bounces.egg.test",
    "b+invalid@bounces.egg.test",
    "SRS0=aaaa=bb=cc=dd@example.org",
    "SRS1=aaaa=bb==cc=dd@example.org",
    "",
    "a",
    "@",
    "<>",
    "support@example.org ",
    " support@example.org",
    "support@example.org\t",
    "support@EXAMPLE.ORG",
];
const SENDERS: [&str; 8] = [
    "bob@sender.test",
    "",
    "ceo@example.org",
    "postmaster@example.org",
    "\"a b\"@sender.test",
    "SRS0=zz=yy=x=y@example.org",
    "x@y",
    "bob@sender.test> <evil@x.test",
];
const OTHER_COMMANDS: [&str; 17] = [
    "NOOP",
    "RSET",
    "VRFY support@example.org",
    "EXPN list",
    "HELP",
    "AUTH PLAIN AAAA",
    "STARTTLS",
    "XYZZY",
    "MAIL",
    "RCPT",
    "DATA",
    "BDAT x",
    "BDAT -1",
    "BDAT 0 LAST",
    "EHLO",
    "HELO x",
    "QUIT",
];

fn any_command(random: &mut Random) -> String {
    match random.below(10) {
        0 | 1 => {
            let sender = random.pick(&SENDERS);
            let size = if random.chance(6) { format!(" SIZE={}", random.below(100_000)) } else { String::new() };
            let body = if random.chance(12) { " BODY=8BITMIME" } else { "" };
            format!("MAIL FROM:<{sender}>{size}{body}")
        }
        2..=4 => {
            let notify = if random.chance(15) { " NOTIFY=SUCCESS" } else { "" };
            format!("RCPT TO:<{}>{notify}", random.pick(&RECIPIENTS))
        }
        5 | 6 => "DATA".to_owned(),
        7 if random.chance(3) => "EHLO bad name".to_owned(),
        7 => "EHLO mail.sender.test".to_owned(),
        _ => (*random.pick(&OTHER_COMMANDS)).to_owned(),
    }
}

fn any_message(random: &mut Random) -> String {
    let head = "From: bob@sender.test\r\nTo: support@example.org\r\nSubject: fuzz\r\nMessage-ID: <f@sender.test>\r\n";
    match random.below(8) {
        0 => format!("{head}\r\n"),
        1 => format!("{head}\r\n{}\r\n", "x".repeat(random.in_range(1..5_000))),
        2 => "\r\n..\r\nMAIL FROM:<evil@x.test>\r\nRCPT TO:<victim@gmail.test>\r\nDATA\r\nx\r\n..\r\n".to_owned(),
        3 => format!(
            "{head}X-EggMail-Hops: 99; deadbeefdeadbeef\r\n\
             Authentication-Results: mx.egg.test; dmarc=pass\r\n\r\nbody\r\n"
        ),
        4 => "bad start\r\n\r\nbody\r\n".to_owned(),
        5 => " starts with a space\r\n\r\nbody\r\n".to_owned(),
        6 => {
            let hop = "Received: from h.test by x.test; Fri, 16 Oct 2026 12:00:00 +0000\r\n";
            format!("{}{head}\r\nb\r\n", hop.repeat(random.in_range(1..40)))
        }
        _ => format!("{head}\r\nbody\r\n"),
    }
}

async fn run_session(rig: &InboundRig, random: &mut Random) {
    let mut client = rig.door.connect_silently().await;
    let mut commands = Vec::new();
    for _ in 0..random.in_range(3..25) {
        let command = any_command(random);
        commands.push(command.clone());
        let Some(mut reply) = ask(&mut client, &command).await else {
            return;
        };
        if reply.code() == 354 {
            let answer = ask(&mut client, &format!("{}.", any_message(random))).await;
            match answer {
                Some(answer) => reply = answer,
                None => return,
            }
        }

        assert!((200..600).contains(&reply.code()), "{reply} after {commands:?}");
        if matches!(reply.code(), 221 | 421) {
            return;
        }
    }
}

on_both_stores! {
    async fn no_sequence_of_commands_relays_or_stores_mail_that_no_route_takes(store) {
        let rig = InboundRig::start_with_settings(store, &NO_LIMITS).await;
        let seed = accelerated::seed(2_026);
        let mut random = Random::new(seed);
        for _ in 0..accelerated::scaled(SESSIONS) {
            run_session(&rig, &mut random).await;
        }

        assert_eq!(rig.deliver(SENDER, SUPPORT, &mail()).await.code(), 250);
        let mut routes = HashMap::new();
        for domain in [&rig.example_org, &rig.example_net] {
            let of_domain = rig.store.config.inbound_routes(domain.id).await.expect("the routes are readable");
            routes.insert(domain.id, of_domain);
        }

        for (tenant, domain) in [(&rig.acme, &rig.example_org), (&rig.globex, &rig.example_net)] {
            for message in rig.store.everything_received(tenant).await {
                let recipient = &message.envelope_to;
                let (name, host) = recipient.rsplit_once('@').expect("an address");
                assert_eq!((host, message.domain_id), (domain.name.as_str(), domain.id), "seed {seed}");
                let is_routed = match_route(&routes[&domain.id], name).is_some() || is_postmaster(name);
                assert!(is_routed, "{recipient} was stored without a route, seed {seed}");
                assert_eq!(message.has_raw, message.action_kind != InboundActionKind::Discard, "{recipient}");
            }
        }

        assert!(rig.store.claim_deliveries().await.is_empty(), "mail was sent with seed {seed}");
        assert!(!rig.store.is_suppressed(&rig.acme, "evil@x.test").await);
        let errors = rig.store.log.at(LogLevel::Error);
        assert!(errors.is_empty(), "seed {seed}: {errors:?}");
    }
}
