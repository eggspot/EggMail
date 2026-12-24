use eggmail_core::ids;
use eggmail_mime::builder::generate_message_id;
use eggmail_mime::inspection::{contains_bare_cr, contains_bare_lf, has_eight_bit_body, has_utf8_headers, inspect};
use eggmail_mime::{
    AddressList, Attachment, ContentTransferEncoding, HeaderId, HeaderList, HeaderPolicy, MessageBuilder,
    MessageBuilderOptions, MimeAnomalies, MimeError,
};
use eggmail_testkit::ManualClock;
use uuid::Uuid;

use crate::support::{BUILD_TIME, build, builder, builder_options, builder_with, mailbox, parse, text_of, type_tree};

fn attachment(name: &str, content_type: &str, content: &[u8]) -> Attachment {
    Attachment::new(name, content_type, content.to_vec()).expect("a valid attachment")
}

fn is_generated_id(id: &str, domain: &str) -> bool {
    id.split_once('@').is_some_and(|(id, host)| id.len() == 32 && Uuid::try_parse(id).is_ok() && host == domain)
}

fn refuses_injection(builder: &MessageBuilder) -> bool {
    matches!(builder.build(), Err(MimeError::HeaderInjection(_)))
}

fn cannot_build(builder: &MessageBuilder) -> bool {
    matches!(builder.build(), Err(MimeError::CannotBuild(_)))
}

fn utf8_options() -> MessageBuilderOptions {
    MessageBuilderOptions { allow_utf8_headers: true, ..builder_options() }
}

#[test]
fn a_minimal_text_message_is_built() {
    let built = builder().build().expect("a message");
    let text = text_of(&built.content);
    assert!(text.starts_with("Date: Mon, 05 Oct 2026 12:00:00 +0000\r\nFrom: Alice <alice@example.com>\r\n"));
    let message_id = format!("Message-ID: {}\r\n", built.message_id);
    for field in [
        "To: Bob <bob@example.net>\r\n",
        "Subject: Hello\r\n",
        "MIME-Version: 1.0\r\n",
        "Content-Type: text/plain; charset=us-ascii\r\n",
        "Content-Transfer-Encoding: 7bit\r\n",
        &message_id,
    ] {
        assert!(text.contains(field), "{field}");
    }

    assert!(text.ends_with("\r\n\r\nHi there\r\n"));
    assert_eq!(built.date, BUILD_TIME);
    assert!(is_generated_id(built.message_id.trim_matches(['<', '>']), "mail.example.com"));
}

#[test]
fn a_message_id_carries_its_time_and_is_unique() {
    let clock = ManualClock::starting_at(BUILD_TIME);
    let first = generate_message_id("example.com", &clock).expect("a message id");
    assert_ne!(Ok(&first), generate_message_id("example.com", &clock).as_ref());
    let id = Uuid::try_parse(&first[1..33]).expect("a UUID");
    assert_eq!(ids::timestamp(id), Some(BUILD_TIME));
    assert!(generate_message_id("not a domain", &clock).is_err());
}

#[test]
fn every_line_ends_in_crlf() {
    let mut builder = builder();
    builder.text_body = Some("line1\nline2\rline3\r\nline4".to_owned());
    let content = build(&builder);
    assert!(!contains_bare_lf(&content) && !contains_bare_cr(&content));
    assert_eq!(parse(&content).root().text(1000).text, "line1\r\nline2\r\nline3\r\nline4\r\n");
}

#[test]
fn a_long_non_ascii_subject_is_encoded_and_folded() {
    let subject = format!("Grüße aus München – {}", ["sehr lange Betreffzeile"; 8].join(" "));
    let mut builder = builder();
    builder.subject = Some(subject.clone());
    let content = build(&builder);
    assert!(content.is_ascii());
    assert!(text_of(&content).lines().all(|line| line.len() <= 78));
    let headers = HeaderList::parse(&content);
    let header = headers.first(HeaderId::Subject).expect("a subject");
    assert!(header.raw().contains(&b'\n'));
    assert_eq!(header.decoded_value(), subject);
}

#[test]
fn utf8_headers_are_written_when_allowed() {
    let mut builder = builder_with(utf8_options());
    builder.subject = Some("Grüße".to_owned());
    let content = build(&builder);
    assert!(text_of(&content).contains("Subject: Grüße\r\n"));
    assert!(has_utf8_headers(&content));
}

#[test]
fn a_subject_that_looks_like_an_encoded_word_reads_back_unchanged() {
    let subject = "=?utf-8?q?not_encoded?= Grüße";
    for options in [builder_options(), utf8_options()] {
        let mut builder = builder_with(options);
        builder.subject = Some(subject.to_owned());
        let content = build(&builder);
        let headers = HeaderList::parse(&content);
        assert_eq!(headers.first(HeaderId::Subject).map(|header| header.decoded_value()).as_deref(), Some(subject));
    }
}

#[test]
fn text_and_html_make_an_alternative() {
    let mut builder = builder();
    builder.html_body = Some("<p>Hi <b>there</b></p>".to_owned());
    let content = build(&builder);
    let message = parse(&content);
    assert_eq!(type_tree(message.root()), "multipart/alternative(text/plain,text/html)");
    assert_eq!(message.anomalies(), MimeAnomalies::NONE);
    let texts: Vec<_> = message.root().children().iter().map(|child| child.text(100).text).collect();
    assert_eq!(texts, ["Hi there", "<p>Hi <b>there</b></p>"]);
}

#[test]
fn one_body_or_none_makes_a_single_part() {
    let mut builder = builder();
    builder.text_body = None;
    assert_eq!(parse(&build(&builder)).root().text(100).text, "");
    builder.html_body = Some("<p>x</p>".to_owned());
    assert_eq!(type_tree(parse(&build(&builder)).root()), "text/html");
}

#[test]
fn attachments_and_inline_files_are_nested_as_clients_expect() {
    let pdf: Vec<u8> = (0..5000_u32).map(|i| i.to_le_bytes()[0]).collect();
    let mut logo = attachment("logo.png", "image/png", &[1, 2, 3, 4, 5]);
    logo.is_inline = true;
    logo.content_id = Some("<logo@x>".to_owned());
    let mut builder = builder();
    builder.html_body = Some("<img src=\"cid:logo@x\">".to_owned());
    builder.attachments = vec![logo, attachment("..\\evil/dir/report é.pdf", "application/pdf", &pdf)];
    let content = build(&builder);
    let message = parse(&content);
    assert_eq!(
        type_tree(message.root()),
        "multipart/mixed(multipart/alternative(text/plain,multipart/related(text/html,image/png)),application/pdf)"
    );
    assert_eq!(message.anomalies(), MimeAnomalies::NONE);
    let image = message.parts().find(|part| part.content_type().media_type() == "image").expect("the image");
    assert_eq!(image.content_id().as_deref(), Some("logo@x"));
    assert!(image.disposition().is_some_and(|disposition| disposition.is_inline()));
    assert_eq!(*image.decoded_body(), [1, 2, 3, 4, 5]);
    let report = &message.root().children()[1];
    assert_eq!(report.file_name().as_deref(), Some("report é.pdf"));
    assert!(report.is_attachment());
    assert_eq!(*report.decoded_body(), *pdf);
    assert!(inspect(&content).longest_body_line <= 76);
}

#[test]
fn an_attached_message_is_written_as_it_is() {
    let mut builder = builder();
    let forwarded = b"Subject: inner\nFrom: a@example.org\n\nHello\n";
    builder.attachments.push(attachment("forwarded.eml", "message/rfc822", forwarded));
    let content = build(&builder);
    let message = parse(&content);
    assert_eq!(message.anomalies(), MimeAnomalies::NONE);
    assert_eq!(type_tree(message.root()), "multipart/mixed(text/plain,message/rfc822(text/plain))");
    let written = text_of(&content);
    assert!(written.contains("\r\n\r\nSubject: inner\r\nFrom: a@example.org\r\n\r\nHello\r\n"), "{written}");
    assert!(written.contains("filename=forwarded.eml"), "{written}");
}

#[test]
fn an_attached_message_that_needs_an_encoding_becomes_a_plain_file() {
    let long_line = format!("Subject: x\r\n\r\n{}", "a".repeat(1200));
    for inner in ["Subject: x\r\n\r\nCafé".as_bytes(), b"Subject: x\r\n\r\n\0", long_line.as_bytes()] {
        let mut builder = builder();
        builder.attachments.push(attachment("forwarded.eml", "message/rfc822", inner));
        let content = build(&builder);
        let message = parse(&content);
        assert_eq!(type_tree(message.root()), "multipart/mixed(text/plain,application/octet-stream)");
        let file = &message.root().children()[1];
        assert_eq!(file.file_name().as_deref(), Some("forwarded.eml"));
        assert_eq!(*file.decoded_body(), *inner);
    }
}

#[test]
fn an_inline_file_gets_a_content_id_and_needs_an_html_body() {
    let mut image = attachment("a.png", "image/png", &[1]);
    image.is_inline = true;
    let mut builder = builder();
    builder.attachments.push(image);
    assert_eq!(type_tree(parse(&build(&builder)).root()), "multipart/mixed(text/plain,image/png)");

    builder.html_body = Some("<p/>".to_owned());
    let content = build(&builder);
    let message = parse(&content);
    let ids: Vec<String> = message.parts().filter_map(|part| part.content_id()).collect();
    assert_eq!(ids.len(), 1);
    assert!(is_generated_id(&ids[0], "mail.example.com"), "{}", ids[0]);
}

#[test]
fn the_encoding_of_a_body_depends_on_its_text() {
    let french = "Café crème brûlée, présenté à la carte avec beaucoup de texte pour rester surtout ASCII.";
    let cases =
        [(french, ContentTransferEncoding::QuotedPrintable), ("世界你好世界你好", ContentTransferEncoding::Base64)];
    for (text, encoding) in cases {
        let mut builder = builder();
        builder.text_body = Some(text.to_owned());
        let content = build(&builder);
        let message = parse(&content);
        assert_eq!(message.root().transfer_encoding(), encoding);
        assert_eq!(message.root().text(1000).text.trim_end(), text);
    }
}

#[test]
fn an_eight_bit_body_is_written_when_allowed() {
    let mut builder = builder_with(MessageBuilderOptions { allow_eight_bit_body: true, ..builder_options() });
    builder.text_body = Some("Café".to_owned());
    let content = build(&builder);
    assert!(has_eight_bit_body(&content));
    assert_eq!(parse(&content).root().transfer_encoding(), ContentTransferEncoding::EightBit);
}

#[test]
fn no_body_line_is_longer_than_998_bytes() {
    let html = format!("<p>{}</p>", "x".repeat(4000));
    let cases = [
        ("a".repeat(5000), None),
        ("word ".repeat(3000), Some(html)),
        ("é".repeat(3000), None),
        ("with\0nul and \u{1} control".to_owned(), None),
    ];
    for (text, html) in cases {
        let mut builder = builder();
        builder.text_body = Some(text.clone());
        builder.html_body = html;
        let content = build(&builder);
        let found = inspect(&content);
        assert!(found.longest_body_line <= 998 && !found.has_nul);
        let message = parse(&content);
        let plain = message.parts().find(|part| part.content_type().subtype() == "plain").expect("the text part");
        assert_eq!(plain.text(100_000).text.trim_end_matches(['\r', '\n']), text);
    }
}

#[test]
fn a_long_recipient_list_is_folded() {
    let mut builder = builder();
    for i in 0..40 {
        let address = format!("Person Number {i} <person{i}@subdomain.example.org>");
        builder.cc.push(eggmail_mime::Mailbox::parse(&address).expect("a valid mailbox"));
    }

    let content = build(&builder);
    assert!(text_of(&content).lines().all(|line| line.len() <= 78));
    let cc = HeaderList::parse(&content).first_value(HeaderId::Cc).expect("a Cc header");
    assert_eq!(AddressList::parse(&cc).mailbox_count(), 40);
}

#[test]
fn blind_copies_are_written_only_when_asked_for() {
    let mut builder = builder();
    builder.bcc.push(mailbox(None, "secret@example.org"));
    assert!(!text_of(&build(&builder)).contains("secret"));
    builder.include_bcc_header = true;
    assert!(text_of(&build(&builder)).contains("Bcc: secret@example.org\r\n"));
}

#[test]
fn reply_headers_get_their_angle_brackets() {
    let mut builder = builder();
    builder.reply_to.push(mailbox("Support", "support@example.com"));
    builder.sender = Some(mailbox(None, "bounce@example.com"));
    builder.in_reply_to = Some("orig@example.org".to_owned());
    builder.references = vec!["<r1@example.org>".to_owned(), "r2@example.org".to_owned()];
    builder.message_id = Some("fixed-id@mail.example.com".to_owned());
    let content = build(&builder);
    let headers = HeaderList::parse(&content);
    let expected = [
        (HeaderId::ReplyTo, "Support <support@example.com>"),
        (HeaderId::Sender, "bounce@example.com"),
        (HeaderId::InReplyTo, "<orig@example.org>"),
        (HeaderId::References, "<r1@example.org> <r2@example.org>"),
        (HeaderId::MessageId, "<fixed-id@mail.example.com>"),
    ];
    for (id, value) in expected {
        assert_eq!(headers.first_value(id).as_deref(), Some(value));
    }
}

#[test]
fn custom_headers_may_not_replace_the_ones_the_server_writes() {
    let mut builder = builder();
    builder.add_header("X-Campaign", "spring é").expect("an allowed header");
    builder.add_header("List-Unsubscribe", "<mailto:u@example.com>").expect("an allowed header");
    let content = build(&builder);
    let headers = HeaderList::parse(&content);
    let campaign = headers.first_named("X-Campaign").map(|header| header.decoded_value());
    assert_eq!(campaign.as_deref(), Some("spring é"));
    assert_eq!(headers.first_value_named("List-Unsubscribe").as_deref(), Some("<mailto:u@example.com>"));
    for name in [
        "From",
        "to",
        "Subject",
        "Return-Path",
        "Received",
        "DKIM-Signature",
        "Authentication-Results",
        "Content-Type",
        "Message-ID",
        "X-Mta-Internal",
        "Resent-From",
        "MIME-Version",
    ] {
        assert!(matches!(builder.add_header(name, "x"), Err(MimeError::CannotBuild(_))), "{name}");
    }
}

#[test]
fn an_allow_list_restricts_custom_headers_further() {
    let policy = HeaderPolicy { allowed: vec!["X-Tag".to_owned(), "List-*".to_owned()], ..HeaderPolicy::default() };
    let mut builder = builder_with(MessageBuilderOptions { header_policy: policy, ..builder_options() });
    assert!(builder.add_header("x-tag", "1").is_ok());
    assert!(builder.add_header("List-Id", "<l.example.com>").is_ok());
    assert!(builder.add_header("X-Other", "1").is_err());
    assert!(builder.add_header("From", "x@y.example").is_err());
    assert_eq!(builder.custom_headers().len(), 2);

    let open = MessageBuilderOptions { header_policy: HeaderPolicy::allow_all(), ..builder_options() };
    assert!(builder_with(open).add_header("Received", "from x").is_ok());
}

#[test]
fn a_custom_header_cannot_inject_another() {
    let cases = [
        ("X-Test", "value\r\nBcc: evil@example.com"),
        ("X-Test", "value\nBcc: evil@example.com"),
        ("X-Test", "value\rBcc: evil@example.com"),
        ("X-Test", "va\0lue"),
        ("X-Test", "va\u{1}lue"),
        ("X-Test", "va\u{7f}lue"),
        ("X-Te\r\nst", "value"),
        ("X-Te\nst", "value"),
        ("X-Te\0st", "value"),
        ("X-Te st", "value"),
        ("X-Te:st", "value"),
        ("", "value"),
        ("X-Tést", "value"),
    ];
    for (name, value) in cases {
        let result = builder().add_header(name, value);
        assert!(matches!(result, Err(MimeError::HeaderInjection(_))), "{name:?}: {value:?}");
    }
}

#[test]
fn nothing_the_caller_sets_can_inject_a_header() {
    for evil in ["x\r\nBcc: e@x.example", "x\nBcc: e@x.example", "x\0y", "x\ry"] {
        let mut subject = builder();
        subject.subject = Some(evil.to_owned());
        assert!(refuses_injection(&subject), "{evil:?}");
        let mut from = builder();
        from.from = Some(mailbox(evil, "alice@example.com"));
        assert!(refuses_injection(&from), "{evil:?}");
        let mut message_id = builder();
        message_id.message_id = Some(evil.to_owned());
        assert!(message_id.build().is_err(), "{evil:?}");
        let mut reply = builder();
        reply.in_reply_to = Some(evil.to_owned());
        assert!(reply.build().is_err(), "{evil:?}");
        assert!(Attachment::new(evil, "image/png", Vec::new()).is_err(), "{evil:?}");
        assert!(Attachment::new("a.png", evil, Vec::new()).is_err(), "{evil:?}");
    }
}

#[test]
fn a_display_name_with_a_control_character_is_refused_but_a_tab_is_not() {
    for name in ["Alice\u{b}PNG", "Alice\u{1b}[31m", "Alice\u{7f}", "Ali\u{2028}ce"] {
        for options in [builder_options(), utf8_options()] {
            let mut builder = builder_with(options);
            builder.from = Some(mailbox(name, "alice@example.com"));
            assert!(refuses_injection(&builder), "{name:?}");
        }
    }

    let mut tabbed = builder();
    tabbed.from = Some(mailbox("Alice\tSmith", "alice@example.com"));
    assert!(text_of(&build(&tabbed)).contains("Alice\tSmith"));
}

#[test]
fn a_message_that_cannot_be_written_is_an_error() {
    let mut without_from = builder();
    without_from.from = None;
    assert!(cannot_build(&without_from));
    let bad_domain = MessageBuilderOptions { message_id_domain: "bad domain".to_owned(), ..builder_options() };
    assert!(cannot_build(&builder_with(bad_domain)));
    let mut unfoldable = builder_with(utf8_options());
    unfoldable.subject = Some("a".repeat(1200));
    assert!(cannot_build(&unfoldable));
    let mut bad_content_id = builder();
    let mut image = attachment("a.png", "image/png", &[1]);
    image.content_id = Some("bad id with spaces".to_owned());
    bad_content_id.attachments.push(image);
    assert!(cannot_build(&bad_content_id));
    for content_type in ["multipart/mixed", "garbage"] {
        assert!(Attachment::new("a", content_type, Vec::new()).is_err(), "{content_type}");
    }
}

#[test]
fn a_long_url_in_a_custom_header_is_kept_whole_up_to_the_line_limit() {
    let url = format!("<https://example.com/u?{}>", "a".repeat(900));
    let mut builder = builder();
    builder.add_header("List-Unsubscribe", &url).expect("an allowed header");
    let content = build(&builder);
    assert!(inspect(&content).longest_header_line <= 998);
    assert_eq!(HeaderList::parse(&content).first_value_named("List-Unsubscribe").as_deref(), Some(url.as_str()));
    builder.add_header("X-Too-Long", &"a".repeat(1200)).expect("an allowed header");
    assert!(cannot_build(&builder));
}

#[test]
fn a_very_long_word_in_a_subject_is_encoded_so_that_it_folds() {
    let word = "a".repeat(1200);
    let mut builder = builder();
    builder.subject = Some(word.clone());
    let content = build(&builder);
    assert!(inspect(&content).longest_header_line <= 998);
    let subject = HeaderList::parse(&content).first(HeaderId::Subject).map(|header| header.decoded_value());
    assert_eq!(subject, Some(word));
}

#[test]
fn each_message_has_its_own_boundary() {
    let mut builder = builder();
    builder.html_body = Some("<p/>".to_owned());
    let boundary = || {
        let content = build(&builder);
        parse(&content).root().content_type().boundary().map(str::to_owned)
    };
    assert_ne!(boundary(), boundary());
}

#[test]
fn long_file_names_are_written_in_sections_that_fit_a_line() {
    let unicode = format!("{}.pdf", ["über 世界 résumé"; 8].join(" "));
    let ascii = format!("{}.txt", "a".repeat(150));
    let mut builder = builder();
    builder.attachments = vec![attachment(&unicode, "application/pdf", &[1]), attachment(&ascii, "text/plain", &[2])];
    let content = build(&builder);
    assert!(text_of(&content).lines().all(|line| line.len() <= 78));
    let message = parse(&content);
    let names: Vec<_> = message.root().children()[1..].iter().filter_map(|part| part.file_name()).collect();
    assert_eq!(names, [unicode, ascii]);
}
