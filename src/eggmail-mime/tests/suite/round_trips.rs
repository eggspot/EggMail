use eggmail_mime::validation::{MessageValidationOptions, validate};
use eggmail_mime::{Attachment, ExtractedContent, MessageBuilderOptions, MessageHeaderEditor, MimeAnomalies, MimeLimits};
use eggmail_testkit::Random;
use mail_parser::MessageParser;

use crate::support::{build, builder, builder_options, builder_with, mailbox, parse};

struct Model {
    subject: String,
    text: Option<String>,
    html: Option<String>,
    attachments: usize,
}

fn models() -> Vec<Model> {
    let model = |subject: &str, text: Option<&str>, html: Option<&str>, attachments| Model {
        subject: subject.to_owned(),
        text: text.map(str::to_owned),
        html: html.map(str::to_owned),
        attachments,
    };
    let long_text = format!("{}\n{}", "x".repeat(3000), "é".repeat(2000));
    let long_html = format!("<p>{}</p>", "y".repeat(5000));
    let long_subject = ["Sehr langer Betreff mit Ümlauten"; 12].join(" ");
    vec![
        model("Hello", Some("Plain body"), None, 0),
        model("Grüße aus München – 世界", Some("Café crème € 100\nline two\n"), None, 0),
        model("H", None, Some("<p>café 世界</p>"), 0),
        model("Alt", Some("plain é"), Some("<p>html é</p>"), 0),
        model("Att", Some("see attached"), None, 1),
        model("Mix", Some("plain"), Some("<p>html</p>"), 3),
        model("Long", Some(&long_text), Some(&long_html), 0),
        model(&long_subject, Some("x"), None, 0),
    ]
}

fn same_text(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_owned()
}

#[test]
fn a_built_message_reads_back_the_same_here_and_in_an_independent_parser() {
    for model in models() {
        let payloads: Vec<Vec<u8>> =
            (0..model.attachments).map(|i| Random::new(i as u64).bytes(1000 + i * 777)).collect();
        let names: Vec<String> = (0..model.attachments).map(|i| format!("file {i} é.bin")).collect();
        let mut builder = builder();
        builder.subject = Some(model.subject.clone());
        builder.text_body = model.text.clone();
        builder.html_body = model.html.clone();
        for (name, payload) in names.iter().zip(&payloads) {
            let file = Attachment::new(name, "application/octet-stream", payload.clone());
            builder.attachments.push(file.expect("a valid attachment"));
        }

        let content = build(&builder);
        assert!(content.is_ascii());
        assert!(!validate(&content, &MimeLimits::default(), &MessageValidationOptions::default()).has_errors());
        let message = parse(&content);
        assert_eq!(message.anomalies(), MimeAnomalies::NONE);
        let ours = ExtractedContent::extract(&message, 1 << 20);
        let theirs = MessageParser::default().parse(&content).expect("a message");
        assert_eq!(ours.subject.as_deref(), Some(model.subject.as_str()));
        assert_eq!(theirs.subject(), Some(model.subject.as_str()));
        if let Some(text) = &model.text {
            assert_eq!(ours.text_body.as_deref().map(same_text), Some(same_text(text)));
            assert_eq!(theirs.body_text(0).as_deref().map(same_text), Some(same_text(text)));
        }

        if let Some(html) = &model.html {
            assert_eq!(ours.html_body.as_deref().map(same_text), Some(same_text(html)));
            assert_eq!(theirs.body_html(0).as_deref().map(same_text), Some(same_text(html)));
        }

        let our_names: Vec<_> = ours.attachments.iter().filter_map(|file| file.file_name.clone()).collect();
        assert_eq!(our_names, names);
        let their_files: Vec<_> = theirs
            .attachments()
            .map(|file| (file.attachment_name().unwrap_or_default().to_owned(), file.decoded().into_owned()))
            .collect();
        let expected: Vec<_> = names.into_iter().zip(payloads).collect();
        assert_eq!(their_files, expected);
    }
}

#[test]
fn utf8_headers_read_back_in_an_independent_parser() {
    let options =
        MessageBuilderOptions { allow_utf8_headers: true, allow_eight_bit_body: true, ..builder_options() };
    let mut builder = builder_with(options);
    builder.from = Some(mailbox("Renée", "用户@example.com"));
    builder.subject = Some("Grüße 世界".to_owned());
    builder.text_body = Some("Café 世界".to_owned());
    let content = build(&builder);
    let theirs = MessageParser::default().parse(&content).expect("a message");
    assert_eq!(theirs.subject(), Some("Grüße 世界"));
    let sender = theirs.from().and_then(|from| from.first()).expect("a sender");
    assert_eq!((sender.name(), sender.address()), (Some("Renée"), Some("用户@example.com")));
    assert_eq!(theirs.body_text(0).as_deref().map(same_text).as_deref(), Some("Café 世界"));
}

#[test]
fn an_edited_message_reads_back_in_an_independent_parser() {
    let content = build(&builder());
    let mut editor = MessageHeaderEditor::new(&content);
    editor
        .prepend_received("from client.example.com by mx.example.net with ESMTP; Mon, 12 Oct 2026 08:30:15 +0000")
        .and_then(|editor| editor.prepend_return_path("alice@example.com"))
        .expect("valid edits");
    editor.remove("Message-ID").expect("a valid name");
    let edited = editor.to_bytes();
    let theirs = MessageParser::default().parse(&edited).expect("a message");
    assert_eq!(theirs.message_id(), None);
    assert_eq!(theirs.subject(), Some("Hello"));
    assert!(theirs.received().is_some());
}
