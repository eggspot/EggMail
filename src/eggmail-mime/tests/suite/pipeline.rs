use eggmail_mime::content::MAX_SUBJECT_CHARS;
use eggmail_mime::downgrade::{EightBitDowngrade, downgrade_eight_bit};
use eggmail_mime::inspection::{contains_bare_cr, contains_bare_lf, has_eight_bit_body, inspect};
use eggmail_mime::line_endings::{BareCr, to_crlf};
use eggmail_mime::validation::{MessageValidationOptions, validate};
use eggmail_mime::{
    AddressList, ExtractedContent, HeaderId, HeaderList, MessageHeaderEditor, MimeLimits, MimeMessage, MimePart, date,
};

const MAX_BODY_BYTES: usize = 256 * 1024;

pub(crate) fn run_everything(raw: &[u8], limits: &MimeLimits) {
    check_headers(raw, limits);
    let message = MimeMessage::parse_with(raw, limits);
    check_parts(&message, limits);
    check_content(&message, limits);
    validate(raw, limits, &MessageValidationOptions::default());
    check_editor(raw, limits);
    check_downgrade(raw, limits);
    check_line_endings(raw);
    inspect(raw);
}

fn check_headers(raw: &[u8], limits: &MimeLimits) {
    let headers = HeaderList::parse_with(raw, limits);
    assert!(headers.len() <= limits.max_header_count);
    assert!(headers.body_offset() <= raw.len());
    let mut previous_end = 0;
    for header in &headers {
        assert!(header.offset() >= previous_end);
        previous_end = header.end();
        assert!(previous_end <= raw.len());
        header.name();
        header.decoded_value();
    }

    let address_headers =
        [HeaderId::From, HeaderId::To, HeaderId::Cc, HeaderId::Bcc, HeaderId::ReplyTo, HeaderId::Sender];
    for header in address_headers.into_iter().filter_map(|id| headers.first(id)) {
        let list = AddressList::from_header(header, limits);
        assert!(list.mailbox_count() <= limits.max_addresses);
        list.common_domain();
    }

    if let Some(value) = headers.first_value(HeaderId::Date) {
        date::parse(&value);
    }
}

fn check_parts(message: &MimeMessage<'_>, limits: &MimeLimits) {
    assert!(message.part_count() <= limits.max_parts);
    let mut parts = 0;
    for part in message.parts() {
        parts += 1;
        assert!(part.depth() <= limits.max_depth);
        assert_eq!(&message.raw()[part.offset()..part.end()], part.raw());
        part.content_type().to_string();
        part.file_name();
        part.content_id();
        part.is_attachment();
        assert!(part.text(2000).text.chars().count() <= 2000);
        let mut decoded = Vec::new();
        part.decode_body_to(&mut decoded, 5000);
        assert!(decoded.len() <= 5000);
        assert!(part.decoded_length() <= limits.max_decoded_bytes);
    }

    assert_eq!(parts, message.part_count());
}

fn check_content(message: &MimeMessage<'_>, limits: &MimeLimits) {
    let content = ExtractedContent::extract(message, MAX_BODY_BYTES);
    assert!(content.attachments.len() <= limits.max_parts);
    for body in [&content.text_body, &content.html_body].into_iter().flatten() {
        assert!(!body.contains('\0') && body.len() <= MAX_BODY_BYTES);
    }

    let subject = content.subject.unwrap_or_default();
    assert!(subject.chars().count() <= MAX_SUBJECT_CHARS);
    let names = content.attachments.into_iter().filter_map(|file| file.file_name);
    for line in names.chain([subject]) {
        assert!(!line.contains(char::is_control), "{line:?}");
    }
}

fn check_editor(raw: &[u8], limits: &MimeLimits) {
    let headers = HeaderList::parse_with(raw, limits);
    let mut editor = MessageHeaderEditor::new(raw);
    editor.remove("Bcc").and_then(|editor| editor.remove("Return-Path")).expect("valid names");
    editor
        .prepend_received("from fuzz by test")
        .and_then(|editor| editor.prepend_return_path("a@example.com"))
        .and_then(|editor| editor.append("X-Trace", "1", false))
        .expect("valid fields");
    let edited = editor.to_bytes();
    assert_eq!(HeaderList::parse_with(&edited, limits).body(), headers.body());
}

fn type_tree_without_global_children(part: &MimePart<'_>) -> String {
    let mime_type = part.content_type().mime_type();
    if part.children().is_empty() || part.content_type().is_global_message() {
        return mime_type;
    }

    let children: Vec<String> = part.children().iter().map(type_tree_without_global_children).collect();
    format!("{mime_type}({})", children.join(","))
}

fn check_downgrade(raw: &[u8], limits: &MimeLimits) {
    match downgrade_eight_bit(raw, limits) {
        EightBitDowngrade::NotNeeded => assert!(!has_eight_bit_body(raw)),
        EightBitDowngrade::Impossible(reason) => assert!(!reason.is_empty()),
        EightBitDowngrade::Downgraded(output) => {
            assert!(!has_eight_bit_body(&output));
            assert!(output.len() <= 4 * raw.len() + 4096);
            let tree = |raw| type_tree_without_global_children(MimeMessage::parse_with(raw, limits).root());
            assert_eq!(tree(raw), tree(&output));
        }
    }
}

fn check_line_endings(raw: &[u8]) {
    let normalized = to_crlf(raw, BareCr::ConvertToCrlf);
    assert!(!contains_bare_lf(&normalized) && !contains_bare_cr(&normalized));
    assert!(normalized.len() <= raw.len() * 2);
}
