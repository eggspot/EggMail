use std::sync::Arc;

use eggmail_mime::{Mailbox, MessageBuilder, MessageBuilderOptions, MimeMessage, MimePart};
use eggmail_testkit::ManualClock;
use time::OffsetDateTime;
use time::macros::datetime;

pub(crate) const SIMPLE_MESSAGE: &str = "From: Alice <alice@example.com>\n\
    To: bob@example.net\n\
    Subject: Hello\n\
    Date: Mon, 05 Oct 2026 14:03:09 +0200\n\
    Message-ID: <abc@example.com>\n\
    MIME-Version: 1.0\n\
    Content-Type: text/plain; charset=utf-8\n\
    \n\
    Hello world\n";

pub(crate) const BUILD_TIME: OffsetDateTime = datetime!(2026-10-05 12:00 UTC);

pub(crate) fn crlf(text: &str) -> Vec<u8> {
    text.replace('\n', "\r\n").into_bytes()
}

pub(crate) fn latin1(text: &str) -> Vec<u8> {
    text.chars().map(|c| u8::try_from(u32::from(c)).expect("a Latin-1 character")).collect()
}

pub(crate) fn text_of(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("UTF-8 text")
}

pub(crate) fn with_body(head: &str, body: &[u8]) -> Vec<u8> {
    [head.as_bytes(), body].concat()
}

pub(crate) fn multipart(boundary: &str, parts: &[&str]) -> String {
    let mut text = format!(
        "From: a@example.com\nTo: b@example.net\nSubject: multipart\nMIME-Version: 1.0\n\
         Content-Type: multipart/mixed; boundary=\"{boundary}\"\n\npreamble\n"
    );
    for part in parts {
        text.push_str(&format!("--{boundary}\n{part}\n"));
    }

    text + &format!("--{boundary}--\nepilogue\n")
}

pub(crate) fn type_tree(part: &MimePart<'_>) -> String {
    let mime_type = part.content_type().mime_type();
    if part.children().is_empty() {
        return mime_type;
    }

    let children: Vec<String> = part.children().iter().map(type_tree).collect();
    format!("{mime_type}({})", children.join(","))
}

pub(crate) fn builder_options() -> MessageBuilderOptions {
    MessageBuilderOptions {
        message_id_domain: "mail.example.com".to_owned(),
        clock: Arc::new(ManualClock::starting_at(BUILD_TIME)),
        ..MessageBuilderOptions::default()
    }
}

pub(crate) fn mailbox(name: impl Into<Option<&'static str>>, address: &str) -> Mailbox {
    Mailbox::create(name.into(), address).expect("a valid mailbox")
}

pub(crate) fn builder_with(options: MessageBuilderOptions) -> MessageBuilder {
    let mut builder = MessageBuilder::new(options);
    builder.from = Some(mailbox("Alice", "alice@example.com"));
    builder.to.push(mailbox("Bob", "bob@example.net"));
    builder.subject = Some("Hello".to_owned());
    builder.text_body = Some("Hi there".to_owned());
    builder
}

pub(crate) fn builder() -> MessageBuilder {
    builder_with(builder_options())
}

pub(crate) fn build(builder: &MessageBuilder) -> Vec<u8> {
    builder.build().expect("a message that can be built").content
}

pub(crate) fn parse(raw: &[u8]) -> MimeMessage<'_> {
    MimeMessage::parse(raw)
}
