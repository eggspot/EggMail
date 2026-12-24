use eggmail_mime::structure::MessageEnvelope;
use eggmail_mime::{MessageStructure, MimeLimits, MimeMessage};
use time::macros::datetime;

use super::body_structure::append_body_structure;
use super::envelope::append_envelope;
use super::{Outcome, append_text, internal_date};

fn written(append: impl FnOnce(&mut Vec<u8>)) -> String {
    let mut output = Vec::new();
    append(&mut output);
    String::from_utf8(output).expect("text")
}

fn structure_of(message: &str, is_extensible: bool) -> String {
    let message = message.replace('\n', "\r\n");
    let structure = MessageStructure::of(&MimeMessage::parse(message.as_bytes()));
    written(|output| append_body_structure(output, &structure.root, is_extensible))
}

fn envelope_of(header: &str) -> String {
    let message = format!("{header}\n\n").replace('\n', "\r\n");
    let message = MimeMessage::parse(message.as_bytes());
    let envelope = MessageEnvelope::of(message.headers(), &MimeLimits::default());
    written(|output| append_envelope(output, &envelope))
}

#[test]
fn an_outcome_is_one_line() {
    let cases = [
        (Outcome::ok("Done"), "a1 OK Done\r\n"),
        (Outcome::no("Full").with_code("OVERQUOTA"), "a1 NO [OVERQUOTA] Full\r\n"),
        (Outcome::bad("What?"), "a1 BAD What?\r\n"),
    ];
    for (outcome, expected) in cases {
        assert_eq!(written(|output| outcome.append_to(output, "a1")), expected);
    }
}

#[test]
fn texts_are_quoted_when_they_can_be() {
    let long = "x".repeat(1001);
    let cases = [
        ("plain", "\"plain\"".to_owned()),
        ("", "\"\"".to_owned()),
        ("a \"b\" \\", "\"a \\\"b\\\" \\\\\"".to_owned()),
        ("Phở", "{5}\r\nPhở".to_owned()),
        ("a\r\nb", "{4}\r\na\r\nb".to_owned()),
        (long.as_str(), format!("{{1001}}\r\n{long}")),
    ];
    for (text, expected) in cases {
        assert_eq!(written(|output| append_text(output, text)), expected);
    }
}

#[test]
fn the_date_of_arrival_has_a_fixed_width() {
    assert_eq!(internal_date(datetime!(2026-12-05 03:04:05 UTC)), "\" 5-Dec-2026 03:04:05 +0000\"");
    assert_eq!(internal_date(datetime!(1996-07-17 02:44:25 -7)), "\"17-Jul-1996 09:44:25 +0000\"");
}

#[test]
fn an_envelope_has_ten_fields() {
    let envelope = envelope_of(
        "Date: Wed, 17 Jul 1996 02:23:25 -0700 (PDT)\n\
         From: Terry Gray <gray@cac.example>\n\
         Subject: IMAP4rev1 WG mtg summary\n\
         To: imap@cac.example\n\
         cc: minutes@cnri.example, John Klensin <klensin@mit.example>\n\
         Message-Id: <B27397-0100000@cac.example>",
    );
    let sender = "((\"Terry Gray\" NIL \"gray\" \"cac.example\"))";
    let expected = format!(
        "(\"Wed, 17 Jul 1996 02:23:25 -0700 (PDT)\" \"IMAP4rev1 WG mtg summary\" {sender} {sender} {sender} \
         ((NIL NIL \"imap\" \"cac.example\")) \
         ((NIL NIL \"minutes\" \"cnri.example\")(\"John Klensin\" NIL \"klensin\" \"mit.example\")) \
         NIL NIL \"<B27397-0100000@cac.example>\")"
    );
    assert_eq!(envelope, expected);
    assert_eq!(envelope_of("X-Nothing: here"), "(NIL NIL NIL NIL NIL NIL NIL NIL NIL NIL)");
}

#[test]
fn names_and_subjects_beyond_ascii_travel_as_encoded_words() {
    let envelope = envelope_of("From: =?UTF-8?Q?Anna_Ng=C3=B4?= <anna@example.org>\nSubject: =?utf-8?B?UGjhu58=?=");
    assert!(envelope.is_ascii(), "{envelope}");
    assert_eq!(envelope.to_lowercase().matches("=?utf-8?").count(), 4, "{envelope}");
}

#[test]
fn a_plain_message_is_one_text() {
    let message = "Content-Type: text/plain; charset=US-ASCII\n\none\ntwo\n";
    assert_eq!(structure_of(message, false), "(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"US-ASCII\") NIL NIL \"7BIT\" 10 2)");
    let extensible = "(\"TEXT\" \"PLAIN\" (\"CHARSET\" \"US-ASCII\") NIL NIL \"7BIT\" 10 2 NIL NIL NIL NIL)";
    assert_eq!(structure_of(message, true), extensible);
}

const WITH_ATTACHMENT: &str = "Content-Type: multipart/mixed; boundary=b\n\n\
    --b\nContent-Type: text/html\nContent-Transfer-Encoding: quoted-printable\n\n<p>\n\
    --b\nContent-Type: application/pdf\nContent-Transfer-Encoding: base64\n\
    Content-Disposition: attachment; filename*=utf-8''ho%CC%81a.pdf\n\nAAAA\n--b--\n";

#[test]
fn attachments_are_described_with_their_names() {
    let structure = structure_of(WITH_ATTACHMENT, true);
    assert!(structure.starts_with("((\"TEXT\" \"HTML\" "), "{structure}");
    let attachment = "NIL (\"ATTACHMENT\" (\"FILENAME*\" \"utf-8''ho%CC%81a.pdf\")) NIL NIL)";
    assert!(structure.contains(attachment), "{structure}");
    assert!(structure.ends_with(" \"MIXED\" (\"BOUNDARY\" \"b\") NIL NIL NIL)"), "{structure}");
    let plain = structure_of(WITH_ATTACHMENT, false);
    assert!(plain.ends_with("\"BASE64\" 4) \"MIXED\")"), "{plain}");
}

#[test]
fn a_forwarded_message_brings_its_own_envelope_and_structure() {
    let message = "Content-Type: message/rfc822\n\nSubject: Inner\nContent-Type: text/plain\n\nhello\n";
    let structure = structure_of(message, false);
    assert!(structure.starts_with("(\"MESSAGE\" \"RFC822\" NIL NIL NIL \"7BIT\" "), "{structure}");
    assert!(structure.contains(" (NIL \"Inner\" NIL NIL NIL NIL NIL NIL NIL NIL) (\"TEXT\" \"PLAIN\" "), "{structure}");
    assert!(structure.ends_with(" 7 1) 4)"), "{structure}");
}

#[test]
fn an_empty_multipart_still_has_one_part() {
    let structure = structure_of("Content-Type: multipart/mixed; boundary=b\n\n", false);
    assert_eq!(structure, "((\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 0 0) \"MIXED\")");
}
