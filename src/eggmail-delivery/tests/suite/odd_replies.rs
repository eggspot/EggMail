use eggmail_storage::records::MessageEventType;
use eggmail_testkit::{HostAnswer, HostBehaviour, Moment};

use crate::lab::{Lab, LabOptions};
use crate::rig::{MESSAGE, Mail, RECIPIENT};

type Oddity = fn(Moment<'_>) -> Option<HostAnswer>;

fn chatty_greeting(lines: usize) -> HostAnswer {
    HostAnswer::lines(220, &(0..lines).map(|line| format!("line {line} of a very chatty greeting")).collect::<Vec<_>>())
}

#[tokio::test]
async fn unusual_but_readable_replies_do_not_stop_a_delivery() {
    let oddities: [(&str, Oddity); 4] = [
        ("a long verdict", |moment| {
            let verdict = || HostAnswer::reply(&format!("250 2.0.0 Ok: queued as 4F2E5C0A21 {}", "x".repeat(3_900)));
            (moment == Moment::EndOfData).then(verdict)
        }),
        ("a long greeting", |moment| (moment == Moment::Greeting).then(|| chatty_greeting(100))),
        ("a bare line feed", |moment| {
            let reply = || HostAnswer::raw("250 2.1.0 Ok with a bare LF\n");
            matches!(moment, Moment::Sender { .. }).then(reply)
        }),
        ("a code alone", |moment| (moment == Moment::Greeting).then(|| HostAnswer::raw("220\r\n"))),
    ];
    for (what, oddity) in oddities {
        let (lab, host) = Lab::with_default_host().await;
        host.answer_with(oddity);
        let delivered = lab.deliver(RECIPIENT).await;
        assert_eq!(host.messages().len(), 1, "{what}");
        assert!(delivered.message.expect("the reply").chars().count() <= 1000, "{what}");
    }
}

#[tokio::test]
async fn extensions_with_nonsense_values_do_not_stop_a_delivery() {
    let mut behaviour = HostBehaviour::default().without("SIZE");
    let nonsense = ["SIZE banana", "AUTH", "XFOO bar baz", "STARTTLS-ish", "8BITMIME-ISH"];
    behaviour.extensions.extend(nonsense.map(str::to_owned));
    let (lab, host) = Lab::with_host(LabOptions::default(), behaviour).await;
    lab.deliver(RECIPIENT).await;
    assert_eq!(host.messages().len(), 1);
}

#[tokio::test]
async fn a_host_that_does_not_speak_smtp_delays_the_message_until_it_does() {
    let greetings = [
        "Hello stranger\r\n",
        "SSH-2.0-OpenSSH_9.6\r\n",
        "HTTP/1.1 400 Bad Request\r\n",
        "999 not a real reply\r\n",
        "220-first\r\n221 second\r\n",
        "2200 five\r\n",
        "\0\u{1}\u{2}ÿþ\r\n",
    ];
    for greeting in greetings {
        let (lab, host) = Lab::with_default_host().await;
        host.answer_with(move |moment| {
            (moment == Moment::Greeting).then(|| HostAnswer::raw(greeting).then(HostAnswer::close()))
        });
        let (message_id, _) = lab.defer(RECIPIENT).await;
        assert!(host.messages().is_empty(), "{greeting:?}");
        host.answer_normally();
        lab.retry_and_deliver(message_id).await;
    }
}

#[tokio::test]
async fn replies_that_are_too_long_out_of_step_or_out_of_place_never_count_as_a_delivery() {
    let oddities: [(&str, Oddity); 4] = [
        ("a line over the limit", |moment| {
            let reply = || HostAnswer::reply(&format!("250 2.1.0 {}", "y".repeat(5_000)));
            matches!(moment, Moment::Sender { .. }).then(reply)
        }),
        ("a thousand lines", |moment| (moment == Moment::Greeting).then(|| chatty_greeting(1_000))),
        ("a reply nobody asked for", |moment| {
            let replies = || HostAnswer::raw("250 2.1.0 Ok\r\n250 2.1.0 and another one nobody asked for\r\n");
            matches!(moment, Moment::Sender { .. }).then(replies)
        }),
        ("a completion where data is expected", |moment| {
            (moment == Moment::Data).then(|| HostAnswer::reply("250 2.0.0 Ok, whatever"))
        }),
    ];
    for (what, oddity) in oddities {
        let behaviour = HostBehaviour::default().without("PIPELINING");
        let (lab, host) = Lab::with_host(LabOptions::default(), behaviour).await;
        host.answer_with(oddity);
        let (message_id, _) = lab.defer(RECIPIENT).await;
        assert!(host.messages().is_empty(), "{what}");
        host.answer_normally();
        lab.retry_and_deliver(message_id).await;
        assert_eq!(host.messages().len(), 1, "{what}");
    }
}

#[tokio::test]
async fn an_unreadable_verdict_may_mean_that_the_message_arrived() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| {
        let garbage = || HostAnswer::raw("this is not a reply\r\n").then(HostAnswer::close()).keeping_the_message();
        (moment == Moment::EndOfData).then(garbage)
    });
    let (message_id, _) = lab.defer(RECIPIENT).await;
    assert!(lab.may_have_arrived_twice(message_id).await);
    host.answer_normally();
    lab.retry_and_deliver(message_id).await;
    assert_eq!(host.messages().len(), 2);
}

#[tokio::test]
async fn a_message_with_a_lone_carriage_return_is_never_sent_and_does_not_harm_the_recipient() {
    let (lab, host) = Lab::with_default_host().await;
    let bounced = lab.bounce(Mail::with_text(&format!("{MESSAGE}a lone CR\rin the body\r\n"), &[RECIPIENT])).await;
    assert_eq!(bounced.smtp_code, Some(554));
    assert!(host.messages().is_empty() && !lab.rig.is_suppressed(RECIPIENT).await);
}

#[tokio::test]
async fn a_host_that_only_knows_helo_gets_mail_without_extensions_and_in_seven_bits() {
    let behaviour = HostBehaviour { understands_ehlo: false, ..HostBehaviour::default() };
    let (lab, host) = Lab::with_host(LabOptions::default(), behaviour).await;
    let headers = MESSAGE.split("\r\n\r\n").next().expect("headers");
    let mime = "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit";
    let raw = format!("{headers}\r\n{mime}\r\n\r\nGrüße aus München, a mostly ASCII line.\r\n");
    let message_id = lab.rig.send(Mail::with_text(&raw, &[RECIPIENT])).await;
    let delivered = lab.rig.event(message_id, MessageEventType::Delivered).await;
    let message = host.only_message();
    assert!(message.body.is_ascii() && message.parameters.is_empty(), "{message:?}");
    assert!(message.text().contains("Content-Transfer-Encoding: quoted-printable"));
    assert_eq!(host.only_conversation().verbs()[..2], ["EHLO", "HELO"]);
    let tls = delivered.tls.expect("the details of the session");
    assert!(!tls.used && !tls.start_tls_advertised && tls.plaintext_fallback);
}
