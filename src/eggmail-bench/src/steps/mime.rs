use eggmail_core::{EmailAddress, ids};
use eggmail_mime::content::DEFAULT_MAX_STORED_BODY_BYTES;
use eggmail_mime::header_list::find_body_offset;
use eggmail_mime::{
    AddressList, Attachment, ExtractedContent, HeaderId, HeaderList, Mailbox, MessageBuilder, MessageBuilderOptions,
    MessageHeaderEditor, MimeMessage, inspection,
};

use crate::Result;
use crate::measure::Bench;
use crate::steps::{RECEIVED, message_of_two_kilobytes};

fn message_with_eight_headers() -> Vec<u8> {
    let mut message = "Received: from client.example.com (client.example.com [192.0.2.10])\r\n\tby mx.example.net \
        with ESMTPS id 1234567890; Mon, 05 Oct 2026 14:03:09 +0000\r\nFrom: Alice <alice@example.com>\r\n\
        To: Bob <bob@example.net>, carol@example.org\r\nSubject: =?utf-8?B?SGVsbG8gV8O2cmxk?=\r\n\
        Date: Mon, 05 Oct 2026 14:03:00 +0000\r\nMessage-ID: <abc123@example.com>\r\nMIME-Version: 1.0\r\n\
        Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\n"
        .to_owned();
    for line in 0..20 {
        let text = "Gr=C3=BC=C3=9Fe aus M=C3=BCnchen, this is a line of ordinary body text number";
        message.push_str(&format!("{text} {line}\r\n"));
    }

    message.into_bytes()
}

fn message_with_attachment() -> Result<Vec<u8>> {
    let options = MessageBuilderOptions { message_id_domain: "example.com".to_owned(), ..Default::default() };
    let mut builder = MessageBuilder::new(options);
    builder.from = Some(Mailbox::create(Some("Alice"), "alice@example.com")?);
    builder.to.push(Mailbox::create(Some("Bob"), "bob@example.net")?);
    builder.subject = Some("Report".to_owned());
    builder.text_body = Some("Quarterly numbers are attached, please review. é\n".repeat(40));
    builder.html_body = Some("<p>Quarterly numbers are attached.</p>".to_owned());
    builder.attachments.push(Attachment::new("report.pdf", "application/pdf", vec![0; 200_000])?);
    Ok(builder.build()?.content)
}

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let plain = message_of_two_kilobytes();
    let small = message_with_eight_headers();
    let with_attachment = message_with_attachment()?;
    let parsed = MimeMessage::parse(&plain);
    let sender = parsed.headers().first(HeaderId::From).expect("the message has a sender");

    bench.measure("mime: find the body", async || find_body_offset(&small)).await;
    bench.measure("mime: parse 9 headers", async || HeaderList::parse(&small)).await;
    bench
        .measure("mime: parse headers and the sender", async || {
            let headers = HeaderList::parse(&small);
            let sender = headers.first_value(HeaderId::From).unwrap_or_default();
            AddressList::parse(&sender)
        })
        .await;
    bench.measure("mime: parse 2 KB", async || MimeMessage::parse(&plain)).await;
    bench
        .measure("mime: parse with a 200 KB attachment", async || {
            MimeMessage::parse(&with_attachment)
        })
        .await;
    bench
        .measure("mime: domain of the sender", async || {
            AddressList::from_header(sender, parsed.limits()).common_domain()
        })
        .await;
    bench.measure("mime: inspect 2 KB", async || inspection::inspect(&plain)).await;
    for (name, message) in [("2 KB", &plain), ("quoted-printable", &small), ("a 200 KB attachment", &with_attachment)] {
        let name = format!("mime: parse and extract the content of {name}");
        bench
            .measure(&name, async || {
                let message = MimeMessage::parse(message);
                ExtractedContent::extract(&message, DEFAULT_MAX_STORED_BODY_BYTES)
            })
            .await;
    }

    bench
        .measure("mime: add Received", async || {
            let mut editor = MessageHeaderEditor::new(&plain);
            editor.prepend_raw(RECEIVED.as_bytes()).expect("a header field");
            editor.to_bytes()
        })
        .await;
    bench
        .measure("mime: remove Bcc, add Message-ID, Date and Received", async || {
            let mut editor = MessageHeaderEditor::new(&plain);
            editor
                .remove("Bcc")
                .expect("a header name")
                .prepend_raw(RECEIVED.as_bytes())
                .expect("a header field");
            editor.prepend("Message-ID", "<x@y>", false).expect("a header field");
            editor.prepend("Date", "Mon, 12 Oct 2026 08:00:00 +0000", false).expect("a header field");
            editor.to_bytes()
        })
        .await;
    bench
        .measure("core: a new id and two addresses", async || {
            let recipient = EmailAddress::parse("rcpt0@dest.test", false);
            (ids::new_id(), recipient, EmailAddress::parse("load0@bench.test", false))
        })
        .await;
    Ok(())
}
