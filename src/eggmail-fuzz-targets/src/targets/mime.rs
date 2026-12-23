use eggmail_mime::content::{DEFAULT_MAX_STORED_BODY_BYTES, MAX_SUBJECT_CHARS};
use eggmail_mime::inspection::{contains_bare_cr, contains_bare_lf, inspect};
use eggmail_mime::line_endings::{BareCr, to_crlf};
use eggmail_mime::structure::find_part;
use eggmail_mime::validation::{MessageValidationOptions, validate};
use eggmail_mime::{
    AddressList, ExtractedContent, HeaderId, HeaderList, MessageHeaderEditor, MessageStructure, MimeLimits,
    MimeMessage, date, encoded_words,
};

use crate::text::{has_control, latin1};

const ADDRESS_HEADERS: [HeaderId; 6] =
    [HeaderId::From, HeaderId::To, HeaderId::Cc, HeaderId::Bcc, HeaderId::ReplyTo, HeaderId::Sender];
const LONGEST_HEADER_VALUE: usize = 4096;
const LONGEST_ENCODED_WORDS: usize = 70_000;
const SHOWN_TEXT: usize = 2000;
const LONGEST_SHOWN_TEXT: usize = SHOWN_TEXT * 3;
const SHOWN_BYTES: usize = 5000;

pub(crate) fn run(input: &[u8]) {
    let limits = MimeLimits::default();
    let headers = HeaderList::parse_with(input, &limits);
    check_headers(&headers, &limits);
    let message = MimeMessage::parse_with(input, &limits);
    check_parts(&message);
    check_content(&message);
    check_structure(&message);
    let _ = validate(input, &limits, &MessageValidationOptions::default());
    check_editing(input, &headers);
    check_line_endings(input);
    let _ = inspect(input);
    let _ = encoded_words::decode(&latin1(&input[..input.len().min(LONGEST_ENCODED_WORDS)]));
}

fn check_headers(headers: &HeaderList<'_>, limits: &MimeLimits) {
    assert!(headers.len() <= limits.max_header_count, "{} headers", headers.len());
    assert!(headers.body_offset() <= headers.data().len(), "the body starts after the end");
    let mut previous_end = 0;
    for header in headers.iter() {
        assert!(header.offset() >= previous_end, "headers overlap or are out of order");
        previous_end = header.offset() + header.length_with_line_ending();
        assert!(previous_end <= headers.data().len(), "a header goes on after the end");
        let _ = (header.name(), header.value_up_to(LONGEST_HEADER_VALUE), header.decoded_value());
        let _ = (header.unfolded_value_bytes(), header.name_is("from"));
    }

    for header in ADDRESS_HEADERS.into_iter().filter_map(|id| headers.first(id)) {
        let list = AddressList::from_header(header, limits);
        assert!(list.mailbox_count() <= 2 * limits.max_addresses, "{} mailboxes", list.mailbox_count());
        for mailbox in list.mailboxes().filter(|mailbox| mailbox.is_valid()) {
            let _ = (mailbox.domain(), mailbox.to_string());
        }
    }

    if let Some(header) = headers.first(HeaderId::Date) {
        let _ = date::parse(&header.value_up_to(256));
    }
}

fn check_parts(message: &MimeMessage<'_>) {
    let limits = message.limits();
    assert!(message.part_count() <= limits.max_parts, "{} parts", message.part_count());
    assert_eq!(message.parts().count(), message.part_count());
    for part in message.parts() {
        assert!(part.depth() <= limits.max_depth + 1, "a part at depth {}", part.depth());
        assert!(part.end() <= message.raw().len(), "a part goes on after the end of the message");
        let _ = (part.content_type().to_string(), part.disposition(), part.file_name(), part.content_id());
        let _ = part.is_attachment();
        assert!(part.text(SHOWN_TEXT).text.len() <= LONGEST_SHOWN_TEXT, "more text than asked for");
        let mut decoded = Vec::new();
        part.decode_body_to(&mut decoded, SHOWN_BYTES);
        assert!(decoded.len() <= SHOWN_BYTES, "more bytes than asked for");
        assert!(part.decoded_length() <= limits.max_decoded_bytes, "more decoded bytes than the limit");
    }
}

fn check_content(message: &MimeMessage<'_>) {
    let content = ExtractedContent::extract(message, DEFAULT_MAX_STORED_BODY_BYTES);
    assert!(content.attachments.len() <= message.limits().max_parts, "more attachments than parts");
    if let Some(subject) = &content.subject {
        assert!(subject.chars().count() <= MAX_SUBJECT_CHARS, "the subject is too long");
        assert!(!has_control(subject), "control character in the subject {subject:?}");
    }

    for body in [&content.text_body, &content.html_body].into_iter().flatten() {
        assert!(!body.contains('\0'), "NUL in extracted text");
        assert!(body.len() <= DEFAULT_MAX_STORED_BODY_BYTES, "extracted text of {} bytes", body.len());
    }

    for name in content.attachments.iter().filter_map(|attachment| attachment.file_name.as_deref()) {
        assert!(!has_control(name), "control character in the file name {name:?}");
    }
}

fn check_structure(message: &MimeMessage<'_>) {
    let structure = MessageStructure::of(message);
    for section in structure.parts().filter_map(|part| part.section.as_deref()) {
        assert!(find_part(message, section).is_some(), "section {section} cannot be found again");
    }
}

fn check_editing(input: &[u8], headers: &HeaderList<'_>) {
    let mut editor = MessageHeaderEditor::new(input);
    editor
        .remove("Bcc")
        .and_then(|editor| editor.remove("Return-Path"))
        .expect("names that are allowed")
        .prepend_received("from fuzz by test")
        .and_then(|editor| editor.prepend_return_path("a@example.com"))
        .and_then(|editor| editor.append("X-Trace", "1", false))
        .expect("values that are allowed");
    let edited = editor.to_bytes();
    let expected: &[u8] = if headers.has_separator() { headers.body() } else { b"" };
    assert_eq!(HeaderList::parse(&edited).body(), expected, "editing the header changed the body");
}

fn check_line_endings(input: &[u8]) {
    let normalized = to_crlf(input, BareCr::ConvertToCrlf);
    assert!(!contains_bare_lf(&normalized) && !contains_bare_cr(&normalized), "a bare line ending is left");
    assert!(normalized.len() <= input.len() * 2, "normalizing more than doubled the size");
}
