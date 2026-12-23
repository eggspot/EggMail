use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::{EmailAddress, SystemClock};
use eggmail_dkim::{DkimSigner, SignerOptions, SigningKey};
use eggmail_mime::inspection::has_eight_bit_body;
use eggmail_smtp_protocol::Capabilities;

use super::{Fit, OutgoingMessage, OutgoingMessageParts, Transmittable};

const ASCII: &str = "From: a@example.org\r\nSubject: s\r\n\r\nbody\r\n";
const EIGHT_BIT: &str = "From: a@example.org\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
    Content-Transfer-Encoding: 8bit\r\n\r\nGrüße\r\n";
const UTF8_HEADERS: &str = "From: Jürgen <a@example.org>\r\n\r\nbody\r\n";
const UTF8_EMBEDDED_HEADERS: &str = "From: a@example.org\r\nMIME-Version: 1.0\r\nContent-Type: message/rfc822\r\n\r\n\
    From: jürgen@example.org\r\n\r\nGrüße\r\n";
const INTERNATIONAL: &str = "пользователь@dest.example";

fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).expect("an address")
}

fn message(raw: &str) -> OutgoingMessageParts {
    OutgoingMessageParts {
        raw: Bytes::copy_from_slice(raw.as_bytes()),
        signer: None,
        sender: address("a@example.org"),
        is_byte_exact: false,
        has_utf8_headers: false,
    }
}

fn server(smtp_utf8: bool, eight_bit_mime: bool) -> Capabilities {
    Capabilities { smtp_utf8, eight_bit_mime, ..Capabilities::default() }
}

fn sendable(fit: Fit) -> Transmittable {
    match fit {
        Fit::Sendable(transmittable) => transmittable,
        Fit::Refused(reply) => panic!("refused: {reply}"),
    }
}

fn fit(parts: OutgoingMessageParts, server: &Capabilities, recipients: &[&str]) -> Fit {
    let recipients: Vec<_> = recipients.iter().map(|recipient| address(recipient)).collect();
    OutgoingMessage::new(parts).fit_to(server, &recipients).expect("nothing to sign")
}

#[test]
fn a_server_without_the_needed_extension_refuses_the_message_with_the_matching_status() {
    let international_sender =
        OutgoingMessageParts { sender: address("пользователь@example.org"), ..message(ASCII) };
    let flagged = OutgoingMessageParts { has_utf8_headers: true, ..message(ASCII) };
    let forward = OutgoingMessageParts { is_byte_exact: true, ..message(EIGHT_BIT) };
    let cases = [
        (message(UTF8_HEADERS), "b@dest.example", "5.6.9", "UTF-8"),
        (flagged, "b@dest.example", "5.6.9", "UTF-8"),
        (international_sender, "b@dest.example", "5.6.7", "the sender address"),
        (message(ASCII), INTERNATIONAL, "5.6.7", "the recipient address"),
        (forward, "b@dest.example", "5.6.1", "forwarded unchanged"),
        (message(UTF8_EMBEDDED_HEADERS), "b@dest.example", "5.6.1", "cannot be converted to 7-bit"),
    ];
    for (parts, recipient, status, text) in cases {
        let Fit::Refused(reply) = fit(parts, &server(false, false), &[recipient]) else {
            panic!("{text}: sent");
        };
        assert_eq!(Some(status), reply.enhanced_code(), "{text}");
        assert!(reply.to_string().contains(text), "{reply}");
    }
}

#[test]
fn only_the_international_recipients_are_left_out() {
    let fit = fit(message(ASCII), &server(false, true), &["b@dest.example", INTERNATIONAL]);
    let transmittable = sendable(fit);
    assert_eq!(vec![address("b@dest.example")], transmittable.envelope.recipients);
    assert!(!transmittable.envelope.needs_smtp_utf8);
    let refused: Vec<_> = transmittable.refused_recipients.iter().map(|(recipient, _)| recipient.as_str()).collect();
    assert_eq!(vec![INTERNATIONAL], refused);
}

#[test]
fn a_capable_server_gets_the_stored_bytes_and_the_extensions_they_need() {
    let cases = [
        (ASCII, "b@dest.example", false, false),
        (ASCII, INTERNATIONAL, true, false),
        (EIGHT_BIT, "b@dest.example", false, true),
        (UTF8_HEADERS, "b@dest.example", true, false),
    ];
    for (raw, recipient, needs_smtp_utf8, has_eight_bit_content) in cases {
        let transmittable = sendable(fit(message(raw), &server(true, true), &[recipient]));
        assert_eq!(raw.as_bytes(), transmittable.message);
        assert_eq!(needs_smtp_utf8, transmittable.envelope.needs_smtp_utf8, "{raw}");
        assert_eq!(has_eight_bit_content, transmittable.envelope.has_eight_bit_content, "{raw}");
    }
}

#[test]
fn each_form_of_the_message_is_signed_once() {
    let key = SigningKey::generate().expect("a key");
    let signer = DkimSigner::new(SignerOptions::new("example.org", "egg1"), key, Arc::new(SystemClock));
    let signer = Some(Arc::new(signer.expect("a signer")));
    let outgoing = OutgoingMessage::new(OutgoingMessageParts { signer, ..message(EIGHT_BIT) });
    let recipients = [address("b@dest.example")];
    let send_to =
        |server: &Capabilities| sendable(outgoing.fit_to(server, &recipients).expect("a signed message")).message;
    let (stored, converted) = (send_to(&server(true, true)), send_to(&server(true, false)));
    for form in [&stored, &converted] {
        assert!(form.starts_with(b"DKIM-Signature:"));
        assert_eq!(1, form.windows(8).filter(|bytes| *bytes == b"\r\nFrom: ").count());
    }

    assert!(stored.ends_with(EIGHT_BIT.as_bytes()));

    assert!(has_eight_bit_body(&stored) && !has_eight_bit_body(&converted));
    assert_eq!(stored.as_ptr(), send_to(&server(true, true)).as_ptr());
    assert_eq!(converted.as_ptr(), send_to(&server(true, false)).as_ptr());
}
