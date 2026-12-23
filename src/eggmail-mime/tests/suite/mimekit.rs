use eggmail_mime::{
    AddressItem, AddressList, ContentTransferEncoding, ContentType, HeaderId, Mailbox, MimeLimits, MimeMessage,
    MimePart, date, encoded_words, transfer_encoding,
};
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::support::text_of;

const MAX_DECODED_BYTES: usize = 1 << 20;
const MOST_BYTES_OF_AN_UNPADDED_GROUP: usize = 2;

fn recorded(kind: &str) -> Vec<Value> {
    let fixtures: Value =
        serde_json::from_str(include_str!("../fixtures/mimekit.json")).expect("what MimeKit read");
    let cases = fixtures[kind].as_array().expect("a list of cases").clone();
    assert!(!cases.is_empty(), "nothing is recorded for {kind}");
    cases
}

fn text<'a>(case: &'a Value, field: &str) -> &'a str {
    case[field].as_str().expect("a text")
}

fn pairs(kind: &str) -> Vec<(String, String)> {
    recorded(kind).into_iter().map(|pair| serde_json::from_value(pair).expect("a pair of texts")).collect()
}

fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

fn mailbox(mailbox: &Mailbox) -> Value {
    json!({ "name": mailbox.display_name(), "address": mailbox.addr_spec() })
}

fn valid_items(list: &AddressList) -> Vec<Value> {
    let item = |item: &AddressItem| match item {
        AddressItem::Mailbox(found) => found.is_valid().then(|| mailbox(found)),
        AddressItem::Group(group) => {
            Some(json!({ "name": group.name, "members": group.members.iter().map(mailbox).collect::<Vec<_>>() }))
        }
    };
    list.items().iter().filter_map(item).collect()
}

fn time_of(time: OffsetDateTime) -> Value {
    json!({ "unix": time.unix_timestamp(), "offsetMinutes": time.offset().whole_minutes() })
}

fn type_of(content_type: &ContentType) -> Value {
    let parameters = content_type.parameters().iter();
    let parameters = parameters.map(|parameter| [parameter.name.to_lowercase(), parameter.value.clone()]);
    json!({ "mimeType": content_type.mime_type(), "parameters": parameters.collect::<Vec<_>>() })
}

fn preamble_of(part: &MimePart<'_>) -> String {
    text_of(part.preamble()).replace("\r\n", "\n").trim().to_owned()
}

fn part_of(part: &MimePart<'_>) -> Value {
    let disposition = part.disposition();
    json!({
        "type": type_of(part.content_type()),
        "disposition": disposition.as_ref().map(|disposition| disposition.disposition().to_lowercase()),
        "fileName": disposition.as_ref().and_then(|disposition| disposition.file_name()),
        "contentId": part.content_id(),
        "preamble": preamble_of(part),
        "content": part.children().is_empty().then(|| latin1(&part.decoded_body())),
        "children": part.children().iter().map(part_of).collect::<Vec<_>>(),
    })
}

fn message_of(raw: &str) -> Value {
    let message = MimeMessage::parse(raw.as_bytes());
    let headers = message.headers();
    let addresses = |id| {
        let list = headers.first(id).map(|header| AddressList::from_header(header, &MimeLimits::default()));
        list.as_ref().map(valid_items).unwrap_or_default()
    };
    let own_headers = headers
        .iter()
        .filter(|header| !header.name().to_lowercase().starts_with("content-"))
        .map(|header| [header.name().into_owned(), text_of(header.raw_value())]);
    let date = headers.first_value(HeaderId::Date);
    json!({
        "headers": own_headers.collect::<Vec<_>>(),
        "subject": headers.first(HeaderId::Subject).map(|header| header.decoded_value()),
        "date": date.map(|date| time_of(date::parse(&date).expect("a date"))),
        "from": addresses(HeaderId::From),
        "to": addresses(HeaderId::To),
        "root": part_of(message.root()),
    })
}

fn decoded(encoding: ContentTransferEncoding, text: &str) -> String {
    let mut output = Vec::new();
    transfer_encoding::decode_to(text.as_bytes(), encoding, MAX_DECODED_BYTES, &mut output);
    latin1(&output)
}

#[test]
fn messages_are_read_as_mimekit_reads_them() {
    for case in recorded("messages") {
        let read = message_of(text(&case, "text"));
        for field in ["headers", "subject", "date", "from", "to", "root"] {
            assert_eq!(read[field], case[field], "{field} of {}", text(&case, "name"));
        }
    }
}

#[test]
fn addresses_are_read_as_mimekit_reads_them() {
    for case in recorded("addresses") {
        let value = text(&case, "text");
        assert_eq!(json!(valid_items(&AddressList::parse(value))), case["items"], "{value}");
    }
}

#[test]
fn encoded_words_are_decoded_as_mimekit_decodes_them() {
    for (value, expected) in pairs("encodedWords") {
        assert_eq!(encoded_words::decode(&value), expected, "{value}");
    }
}

#[test]
fn dates_are_read_as_mimekit_reads_them() {
    for case in recorded("dates") {
        let value = text(&case, "text");
        assert_eq!(date::parse(value).map(time_of).as_ref(), Some(&case["time"]), "{value}");
    }
}

#[test]
fn content_types_are_read_as_mimekit_reads_them() {
    for case in recorded("contentTypes") {
        let value = text(&case, "text");
        assert_eq!(type_of(&ContentType::parse(value)), case["type"], "{value}");
    }
}

#[test]
fn base64_is_decoded_as_by_mimekit_except_that_an_unpadded_last_group_is_kept() {
    for (value, expected) in pairs("base64") {
        let decoded = decoded(ContentTransferEncoding::Base64, &value);
        let kept = decoded.strip_prefix(&*expected).unwrap_or_else(|| panic!("{value}: {decoded:?}, not {expected:?}"));
        assert!(kept.chars().count() <= MOST_BYTES_OF_AN_UNPADDED_GROUP, "{value}: {decoded:?}, not {expected:?}");
    }
}

#[test]
fn quoted_printable_is_decoded_as_mimekit_decodes_it() {
    for (value, expected) in pairs("quotedPrintable") {
        let decoded = decoded(ContentTransferEncoding::QuotedPrintable, &value);
        assert_eq!(decoded.trim_end_matches(' '), expected.trim_end_matches(' '), "{value}");
    }
}
