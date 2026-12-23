use bytes::Bytes;
use eggmail_mime::{HeaderId, HeaderList};
use time::macros::datetime;

use super::{MAX_REFERENCES, MailContent, message_ids};

fn read(message: &str) -> MailContent {
    MailContent::read(Bytes::from(message.replace('\n', "\r\n")))
}

#[test]
fn a_message_is_described_for_lists_threads_and_search() {
    let content = read(
        "From: =?utf-8?q?Anna_L=C3=AA?= <Anna@Example.com>\nTo: Bob <bob@example.org>, carol@example.net\n\
         Subject: =?utf-8?b?QsOhbyBjw6Fv?=\nDate: Tue, 22 Dec 2026 09:30:00 +0700\nMessage-ID: <new@example.com>\n\
         In-Reply-To: <last@example.org>\nReferences: <first@example.org>\n <last@example.org>\n\n\
         Hello Bob,\n\n> an old line\nthe report is ready.\n",
    );

    assert_eq!(content.subject.as_deref(), Some("Báo cáo"));
    assert_eq!(content.from_name.as_deref(), Some("Anna Lê"));
    assert_eq!(content.from_address.as_deref(), Some("Anna@example.com"));
    assert_eq!(content.sent_at, Some(datetime!(2026-12-22 02:30 UTC)));
    assert_eq!(content.message_id_header.as_deref(), Some("<new@example.com>"));
    assert_eq!(content.in_reply_to.as_deref(), Some("<last@example.org>"));
    assert_eq!(content.references, ["<first@example.org>", "<last@example.org>"]);
    assert_eq!(content.snippet, "Hello Bob, the report is ready.");
    for term in ["bao", "anna", "le", "bob", "carol", "report"] {
        assert!(content.search_terms.iter().any(|known| known == term), "{term}: {:?}", content.search_terms);
    }
}

#[test]
fn an_html_message_gets_its_text_from_the_html() {
    let content = read(
        "From: shop@example.com\nSubject: Order\nMIME-Version: 1.0\nContent-Type: text/html\n\n\
         <style>p{}</style><p>Your order &amp; receipt</p>\n",
    );

    assert_eq!(content.snippet, "Your order & receipt");
    assert!(!content.search_terms.iter().any(|term| term == "style" || term == "amp"));
}

#[test]
fn only_attachments_that_are_not_shown_inside_the_text_are_counted() {
    let content = read(
        "From: a@example.com\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=b\n\n\
         --b\nContent-Type: text/html\n\n<img src=\"cid:logo\">\n\
         --b\nContent-Type: image/png\nContent-ID: <logo>\nContent-Disposition: inline; filename=logo.png\n\nx\n\
         --b\nContent-Type: application/pdf\nContent-Disposition: attachment; filename=invoice.pdf\n\ny\n--b--\n",
    );

    assert_eq!(content.attachment_count, 1);
    assert!(content.search_terms.iter().any(|term| term == "invoice"));
}

#[test]
fn a_message_without_usable_headers_is_still_kept() {
    let content = read("\njust text\n");

    assert_eq!((content.subject.as_deref(), content.from_address.as_deref()), (None, None));
    assert_eq!((content.message_id_header.as_deref(), content.sent_at), (None, None));
    assert_eq!(content.snippet, "just text");
}

#[test]
fn message_ids_are_read_from_careless_headers() {
    let cases = [
        ("<a@b>", vec!["<a@b>"]),
        ("<a@b><c@d>", vec!["<a@b>", "<c@d>"]),
        ("Your message of Monday <a@b>", vec!["<a@b>"]),
        ("<a@ b>", vec!["<a@b>"]),
        ("a@b", vec!["a@b"]),
        ("<a@b", vec!["<a@b"]),
        ("", vec![]),
    ];
    for (value, expected) in cases {
        let message = format!("References: {value}\r\n\r\n");
        let headers = HeaderList::parse(message.as_bytes());
        assert_eq!(message_ids(&headers, HeaderId::References), expected, "{value}");
    }
}

#[test]
fn a_very_long_thread_keeps_its_latest_references() {
    let ids: Vec<_> = (0..MAX_REFERENCES + 5).map(|number| format!("<{number}@x>")).collect();
    let content = read(&format!("References: {}\n\ntext\n", ids.join("\n ")));

    assert_eq!(content.references, ids[5..]);
}
