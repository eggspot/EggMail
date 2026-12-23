use eggmail_mime::structure::{self, AttachmentStructure};
use eggmail_mime::{AddressEntry, MessageAddresses, MessageStructure, MimeLimits, MimeMessage, PartStructure};

use crate::support::{SIMPLE_MESSAGE, crlf, multipart, parse};

const PICTURE: &str = "Content-Type: image/png; name=logo.png\nContent-ID: <logo@x>\n\
    Content-Transfer-Encoding: base64\nContent-Disposition: inline\n\nAAEC";
const INVOICE: &str = "Content-Type: application/pdf\nContent-Transfer-Encoding: base64\n\
    Content-Description: The invoice\nContent-Language: en, vi\n\
    Content-Disposition: attachment; filename=invoice.pdf\n\nAAECAw==";
const HTML: &str = "Content-Type: text/html; charset=utf-8\n\n<p>Hi</p>\n<img src=\"cid:logo@x\">";

fn outline(part: &PartStructure) -> String {
    let section = part.section.as_deref().unwrap_or("-");
    let name = format!("{section} {}/{}", part.media_type, part.subtype);
    if part.children.is_empty() {
        return name;
    }

    let children: Vec<String> = part.children.iter().map(outline).collect();
    format!("{name}({})", children.join(", "))
}

fn structure_of(raw: &[u8]) -> MessageStructure {
    MessageStructure::of(&parse(raw))
}

fn entry(name: Option<&str>, address: &str) -> AddressEntry {
    AddressEntry { name: name.map(str::to_owned), address: address.to_owned() }
}

fn nested(depth: usize) -> String {
    let inner = if depth == 0 { "Content-Type: text/plain\n\nx".to_owned() } else { nested(depth - 1) };
    format!("Content-Type: multipart/mixed; boundary=B{depth}\n\n--B{depth}\n{inner}\n--B{depth}--\n")
}

#[test]
fn a_plain_message_is_part_one() {
    let structure = structure_of(&crlf(SIMPLE_MESSAGE));
    assert_eq!(structure.date.as_deref(), Some("Mon, 05 Oct 2026 14:03:09 +0200"));
    let root = &structure.root;
    assert_eq!(outline(root), "1 text/plain");
    assert_eq!(root.parameters, [("charset".to_owned(), "utf-8".to_owned())]);
    assert_eq!((&*root.encoding, root.size, root.lines), ("7bit", "Hello world\r\n".len(), Some(1)));
    assert_eq!(root.attachment, None);
}

#[test]
fn parts_are_numbered_as_mail_clients_ask_for_them() {
    let alternative = "Content-Type: multipart/alternative; boundary=A\n\n--A\n\nHi\n--A\nContent-Type: text/html\n\n\
        <p>Hi</p>\n--A--";
    let forwarded = "Content-Type: message/rfc822\n\nFrom: x@example.com\nSubject: inner\n\ninner";
    let mixed = "Content-Type: message/rfc822\n\nContent-Type: multipart/mixed; boundary=C\n\n--C\n\none\n--C\n\n\
        two\n--C--";
    let cases = [
        (
            multipart("B", &[alternative, INVOICE]),
            "- multipart/mixed(1 multipart/alternative(1.1 text/plain, 1.2 text/html), 2 application/pdf)",
        ),
        (
            multipart("B", &["\nHi", forwarded]),
            "- multipart/mixed(1 text/plain, 2 message/rfc822(2.1 text/plain))",
        ),
        (
            multipart("B", &["\nHi", mixed]),
            "- multipart/mixed(1 text/plain, 2 message/rfc822(- multipart/mixed(2.1 text/plain, 2.2 text/plain)))",
        ),
        (forwarded.to_owned(), "1 message/rfc822(1.1 text/plain)"),
    ];
    for (text, expected) in cases {
        let raw = crlf(&text);
        let message = parse(&raw);
        let structure = MessageStructure::of(&message);
        assert_eq!(outline(&structure.root), expected);
        for part in structure.parts() {
            let Some(section) = part.section.as_deref() else { continue };
            let found = structure::find_part(&message, section).expect("a numbered part is found");
            assert_eq!(found.content_type().mime_type(), format!("{}/{}", part.media_type, part.subtype), "{section}");
            assert_eq!(found.body().len(), part.size, "{section}");
        }
    }
}

#[test]
fn a_part_that_does_not_exist_is_not_found() {
    let raw = crlf(&multipart("B", &["\nHi", INVOICE]));
    let message = parse(&raw);
    for section in ["", "0", "3", "1.1", "2.1", "1.", "x", "-1", "99999999999999999999999"] {
        assert!(structure::find_part(&message, section).is_none(), "{section:?}");
    }
}

#[test]
fn attachments_carry_their_name_and_decoded_size() {
    let structure = structure_of(&crlf(&multipart("B", &[HTML, PICTURE, INVOICE])));
    let attachments: Vec<_> = structure.attachments().collect();
    let [(picture, shown), (invoice, attached)] = attachments.as_slice() else { panic!("{attachments:?}") };
    let logo = AttachmentStructure { file_name: Some("logo.png".to_owned()), size: 3, is_inline: true };
    assert_eq!((picture.section.as_deref(), *shown), (Some("2"), &logo));
    assert_eq!(picture.content_id.as_deref(), Some("<logo@x>"));
    let file = AttachmentStructure { file_name: Some("invoice.pdf".to_owned()), size: 4, is_inline: false };
    assert_eq!((invoice.section.as_deref(), *attached), (Some("3"), &file));
    assert_eq!((invoice.size, invoice.lines), ("AAECAw==".len(), None));
    assert_eq!(invoice.description.as_deref(), Some("The invoice"));
    assert_eq!(invoice.language, ["en", "vi"]);
    let disposition = invoice.disposition.as_ref().expect("the part has a disposition");
    assert_eq!(disposition.kind, "attachment");
    assert_eq!(disposition.parameters, [("filename".to_owned(), "invoice.pdf".to_owned())]);
}

#[test]
fn a_picture_is_only_inline_when_a_page_can_show_it() {
    let structure = structure_of(&crlf(&multipart("B", &["\nHi", PICTURE])));
    let inline: Vec<bool> = structure.attachments().map(|(_, attachment)| attachment.is_inline).collect();
    assert_eq!(inline, [false]);
}

#[test]
fn an_embedded_message_carries_its_envelope() {
    let inner = "Content-Type: message/rfc822\n\nDate: Mon, 05 Oct 2026 14:03:09 +0200\n\
        From: =?utf-8?Q?L=C3=AA_Anh?= <anh@example.com>\nTo: a@example.com, B <b@example.com>\n\
        Subject: =?utf-8?Q?Ch=C3=A0o?=\nMessage-ID: <inner@x>\nIn-Reply-To: <before@x>\n\ninner";
    let structure = structure_of(&crlf(&multipart("B", &[inner])));
    let envelope = structure.root.children[0].envelope.as_ref().expect("the message has an envelope");
    assert_eq!(envelope.subject.as_deref(), Some("Chào"));
    assert_eq!(envelope.date.as_deref(), Some("Mon, 05 Oct 2026 14:03:09 +0200"));
    assert_eq!(envelope.message_id.as_deref(), Some("<inner@x>"));
    assert_eq!(envelope.in_reply_to.as_deref(), Some("<before@x>"));
    assert_eq!(envelope.addresses.from, [entry(Some("Lê Anh"), "anh@example.com")]);
    assert_eq!(envelope.addresses.to, [entry(None, "a@example.com"), entry(Some("B"), "b@example.com")]);
}

#[test]
fn addresses_are_read_from_every_address_field() {
    let raw = crlf(
        "From: A <a@x.example>\nSender: s@x.example\nReply-To: r@x.example\nTo: Team: t1@x.example, t2@x.example;\n\
         Cc: \"C, D\" <c@x.example>\nBcc: undisclosed-recipients:;\n\nx",
    );
    let message = parse(&raw);
    let addresses = MessageAddresses::of(message.headers(), &MimeLimits::default());
    assert_eq!(addresses.from, [entry(Some("A"), "a@x.example")]);
    assert_eq!(addresses.sender, [entry(None, "s@x.example")]);
    assert_eq!(addresses.reply_to, [entry(None, "r@x.example")]);
    assert_eq!(addresses.cc, [entry(Some("C, D"), "c@x.example")]);
    assert!(addresses.bcc.is_empty());
    let recipients: Vec<&str> = addresses.recipients().map(|entry| &*entry.address).collect();
    assert_eq!(recipients, ["t1@x.example", "t2@x.example", "c@x.example"]);
}

#[test]
fn a_structure_survives_being_stored() {
    let deepest = nested(MimeLimits::default().max_depth + 2);
    for text in [SIMPLE_MESSAGE.to_owned(), multipart("B", &[HTML, PICTURE, INVOICE]), deepest] {
        let raw = crlf(&text);
        let structure = MessageStructure::of(&MimeMessage::parse(&raw));
        let stored = serde_json::to_string(&structure).expect("the structure is written");
        assert_eq!(serde_json::from_str::<MessageStructure>(&stored).expect("the structure is read"), structure);
    }
}
