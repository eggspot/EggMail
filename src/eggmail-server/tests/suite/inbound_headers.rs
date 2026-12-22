use eggmail_dsn::ForwardHopMarker;
use eggmail_server::inbound::header_analysis::{HeaderAnalysis, HeaderProblem};

use crate::inbound_rig::HOST;
use crate::intake_rig::hop_marker;

pub(crate) fn analyze(message: &str) -> HeaderAnalysis {
    HeaderAnalysis::of(message.as_bytes(), &[HOST], &hop_marker())
}

fn stored(added_fields: &str, message: &str) -> String {
    let composed = analyze(message).compose(added_fields.as_bytes(), message.as_bytes());
    String::from_utf8(composed).expect("the message is UTF-8")
}

#[test]
fn only_the_fields_that_are_ours_to_write_are_taken_out() {
    let message = "Authentication-Results: mx.egg.test;\r\n dkim=pass\r\n\theader.d=evil.test\r\n\
        X-EggMail-Dmarc: flagged\r\nSubject: kept\r\n folded subject\r\nFrom: a@sender.test\r\n\r\nbody\r\n";
    let expected =
        "Received: x\r\nSubject: kept\r\n folded subject\r\nFrom: a@sender.test\r\n\r\nbody\r\n";
    assert_eq!(stored("Received: x\r\n", message), expected);
    let analysis = analyze(message);
    assert_eq!(analysis.subject.as_deref(), Some("kept folded subject"));
    assert_eq!(analysis.from_domains, ["sender.test"]);
}

#[test]
fn a_message_without_such_fields_keeps_every_byte() {
    let message = "From: a@sender.test\r\nSubject: s\r\n\r\nbody\r\n\r\nX-EggMail-Dmarc: in the body\r\n";
    assert_eq!(stored("P: 1\r\n", message), format!("P: 1\r\n{message}"));
}

#[test]
fn a_disguised_name_of_ours_is_taken_out_too() {
    let disguised = [
        "X-EggMail-Dmarc : flagged\r\n",
        "X-EggMail-Hops\t: 9; 0123456789abcdef\r\n",
        "X-EggMail-Dmarc\u{b}: flagged\r\n",
        "X-Egg\u{c}Mail-Reputation: dnsbl=clean\r\n",
        "X-EggMail-Dmarc flagged\r\n",
        "Authentication-Results : mx.egg.test; dkim=pass\r\n",
        "Authentication-Results\u{b}: mx.egg.test; dkim=pass\r\n",
        "Authentication-Results mx.egg.test; dmarc=pass\r\n",
        "Authentication-Results: MX.EGG.TEST.; dmarc=pass\r\n",
    ];
    for field in disguised {
        let message = format!("X-Other: kept\r\n{field}From: a@sender.test\r\n\r\nbody\r\n");
        assert_eq!(stored("", &message), "X-Other: kept\r\nFrom: a@sender.test\r\n\r\nbody\r\n", "{field:?}");
    }
}

#[test]
fn a_subject_is_decoded_shortened_and_made_harmless() {
    let long = format!("Subject: =?utf-8?Q?caf=C3=A9=01_=07{}?=\r\n\r\n", "x".repeat(400));
    let subject = analyze(&long).subject.expect("a subject");
    assert!(subject.starts_with("café"), "{subject}");
    assert!(subject.chars().count() <= 256 && !subject.contains(char::is_control), "{subject}");

    let reordered = analyze("Subject: invoice \u{202e}txt.exe\u{2066} now\r\n\r\n");
    assert_eq!(reordered.subject.as_deref(), Some("invoice  txt.exe  now"));
    assert_eq!(analyze("Subject: \r\n\r\n").subject, None);
}

#[test]
fn a_message_may_name_three_from_domains() {
    let three = analyze("From: a@one.test, b@two.test\r\nFrom: c@three.test\r\nFrom: d@ONE.test\r\n\r\n");
    assert_eq!(three.from_domains, ["one.test", "two.test", "three.test"]);
    assert_eq!(three.problem, None);
    let four = analyze("From: a@one.test, b@two.test, c@three.test, d@four.test\r\n\r\n");
    assert_eq!(four.problem, Some(HeaderProblem::TooManyFromDomains));
}

#[test]
fn headers_that_cannot_be_read_in_full_are_a_problem() {
    let filler = "X-Filler: x\r\n".repeat(1100);
    assert_eq!(analyze(&format!("{filler}\r\nbody\r\n")).problem, Some(HeaderProblem::TooLarge));
    for blank in [' ', '\t'] {
        let message = format!("{blank}; dkim=pass\r\nFrom: a@sender.test\r\n\r\nbody\r\n");
        assert_eq!(analyze(&message).problem, Some(HeaderProblem::StartsWithWhiteSpace));
    }
}

#[test]
fn only_the_highest_genuine_hop_marker_stays() {
    let marker = hop_marker();
    let body_hash = ForwardHopMarker::body_hash(b"body\r\n");
    let field = |hops: u16, hash: &str| format!("X-EggMail-Hops: {}\r\n", marker.value(hops, hash));
    let (one, two) = (field(1, &body_hash), field(2, &body_hash));
    let of_another_body = field(3, &ForwardHopMarker::body_hash(b"another body"));
    let forged = "X-EggMail-Hops: 9; 0123456789abcdef\r\n";
    let rest = "From: a@sender.test\r\n\r\nbody\r\n";
    let message = format!("{one}{forged}{two}{of_another_body}{two}{rest}");
    let analysis = HeaderAnalysis::of(message.as_bytes(), &[HOST], &marker);
    let composed = analysis.compose(b"", message.as_bytes());
    assert_eq!(String::from_utf8(composed).expect("the message is UTF-8"), format!("{two}{rest}"));
}
