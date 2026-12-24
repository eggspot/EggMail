use eggmail_core::EmailAddress;
use eggmail_dsn::ReadReceipt;
use eggmail_mime::{HeaderId, MimeMessage};
use time::macros::datetime;

fn receipt() -> ReadReceipt {
    ReadReceipt {
        reporting_program: "mail.example.com; EggMail".to_owned(),
        reader: EmailAddress::parse("lan@example.com", true).expect("an address"),
        to: EmailAddress::parse("minh@example.net", true).expect("an address"),
        original_message_id: Some("<one@example.net>".to_owned()),
        original_subject: Some("Hóa đơn".to_owned()),
        read_at: datetime!(2027-01-02 3:04:05 UTC),
        token: Some("abc".to_owned()),
    }
}

#[test]
fn a_read_receipt_names_the_message_and_who_opened_it() {
    let raw = receipt().to_bytes();
    let message = MimeMessage::parse(&raw);
    let header = |id| message.headers().first_value(id).unwrap_or_default().to_string();

    assert!(header(HeaderId::ContentType).starts_with("multipart/report; report-type=disposition-notification"));
    assert_eq!(header(HeaderId::InReplyTo), "<one@example.net>");
    let text = String::from_utf8(raw).unwrap();
    for line in [
        "Auto-Submitted: auto-replied",
        "Reporting-UA: mail.example.com; EggMail",
        "Final-Recipient: rfc822; lan@example.com",
        "Original-Message-ID: <one@example.net>",
        "Disposition: manual-action/MDN-sent-manually; displayed",
    ] {
        assert!(text.contains(&format!("\r\n{line}\r\n")), "{line}");
    }
}

#[test]
fn what_the_sender_wrote_cannot_add_lines_to_a_receipt() {
    let message_id = Some("<one@example.net>\r\nBcc: other@example.org".to_owned());
    let raw = ReadReceipt { original_message_id: message_id, ..receipt() }.to_bytes();

    assert!(!String::from_utf8(raw).unwrap().contains("\r\nBcc:"));
}
