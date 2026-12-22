use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_mime::{ContentTransferEncoding, HeaderId, MimeAnomalies, MimeLimits, MimeMessage};
use eggmail_testkit::{Random, finishes_within_a_minute};

use crate::support::{SIMPLE_MESSAGE, crlf, multipart, parse, type_tree, with_body};

#[test]
fn a_simple_message_is_one_part() {
    let raw = crlf(SIMPLE_MESSAGE);
    let message = parse(&raw);
    assert_eq!(message.part_count(), 1);
    assert_eq!(message.anomalies(), MimeAnomalies::NONE);
    assert_eq!(message.root().content_type().charset().as_deref(), Some("utf-8"));
    let decoded = message.root().text(1000);
    assert_eq!(decoded.text, "Hello world\r\n");
    assert!(!decoded.truncated);
}

#[test]
fn missing_headers_mean_seven_bit_plain_text() {
    let raw = crlf("From: a@example.com\n\nbody\n");
    let message = parse(&raw);
    assert_eq!(message.root().content_type().mime_type(), "text/plain");
    assert_eq!(message.root().transfer_encoding(), ContentTransferEncoding::SevenBit);
}

#[test]
fn a_multipart_has_children_a_preamble_and_an_epilogue() {
    let raw = crlf(&multipart(
        "BOUND",
        &["Content-Type: text/plain\n\nfirst", "Content-Type: text/html\n\n<b>second</b>"],
    ));
    let message = parse(&raw);
    let root = message.root();
    assert_eq!(message.part_count(), 3);
    assert_eq!(message.anomalies(), MimeAnomalies::NONE);
    assert_eq!((root.preamble(), root.epilogue()), (b"preamble".as_slice(), b"epilogue\r\n".as_slice()));
    let bodies: Vec<&[u8]> = root.children().iter().map(|child| child.body()).collect();
    assert_eq!(bodies, [b"first".as_slice(), b"<b>second</b>"]);
    for child in root.children() {
        assert_eq!(child.depth(), 1);
        assert_eq!(&raw[child.offset()..child.end()], child.raw());
        assert_eq!(child.raw().as_ptr(), raw[child.offset()..].as_ptr());
    }
}

#[test]
fn nested_multiparts_are_visited_in_document_order() {
    let inner = "Content-Type: multipart/alternative; boundary=\"IN\"\n\n--IN\nContent-Type: text/plain\n\nplain\n\
                 --IN\nContent-Type: text/html\n\n<p>html</p>\n--IN--";
    let pdf = "Content-Type: application/pdf\nContent-Disposition: attachment; filename=a.pdf\n\nPDFDATA";
    let raw = crlf(&multipart("OUT", &[inner, pdf]));
    let message = parse(&raw);
    let types: Vec<String> = message.parts().map(|part| part.content_type().mime_type()).collect();
    assert_eq!(types, ["multipart/mixed", "multipart/alternative", "text/plain", "text/html", "application/pdf"]);
    assert_eq!(message.root().children()[0].children()[0].depth(), 2);
    assert_eq!(message.root().children()[1].file_name().as_deref(), Some("a.pdf"));
}

#[test]
fn an_embedded_message_is_the_child_of_its_part() {
    let raw = crlf(&multipart(
        "B",
        &["Content-Type: message/rfc822\n\nFrom: inner@example.com\nSubject: inner\n\ninner body"],
    ));
    let message = parse(&raw);
    let part = &message.root().children()[0];
    assert!(part.is_embedded_message());
    let inner = &part.children()[0];
    assert_eq!(inner.headers().first_value(HeaderId::From).as_deref(), Some("inner@example.com"));
    assert_eq!(inner.body(), b"inner body");
}

#[test]
fn the_parts_of_a_digest_are_messages_by_default() {
    let raw = crlf(
        "Content-Type: multipart/digest; boundary=D\n\n--D\n\nFrom: x@example.com\nSubject: s\n\nbody\n--D--\n",
    );
    let message = parse(&raw);
    assert_eq!(type_tree(message.root()), "multipart/digest(message/rfc822(text/plain))");
}

#[test]
fn a_part_without_a_closing_delimiter_runs_to_the_end() {
    let raw = crlf("Content-Type: multipart/mixed; boundary=B\n\n--B\nContent-Type: text/plain\n\nlast part");
    let message = parse(&raw);
    assert!(message.anomalies().has_any(MimeAnomalies::MISSING_CLOSE_DELIMITER));
    assert_eq!(message.root().children().len(), 1);
    assert_eq!(message.root().children()[0].body(), b"last part");
}

#[test]
fn a_multipart_that_cannot_be_split_has_no_children() {
    let long = "b".repeat(1000);
    let cases = [
        ("multipart/mixed".to_owned(), "B", MimeAnomalies::MISSING_BOUNDARY),
        ("multipart/mixed; boundary=".to_owned(), "B", MimeAnomalies::MISSING_BOUNDARY),
        ("multipart/mixed; boundary=\"\"".to_owned(), "B", MimeAnomalies::MISSING_BOUNDARY),
        (format!("multipart/mixed; boundary={long}"), long.as_str(), MimeAnomalies::MISSING_BOUNDARY),
        ("multipart/mixed; boundary=other".to_owned(), "B", MimeAnomalies::MISSING_CLOSE_DELIMITER),
    ];
    for (content_type, boundary, anomaly) in cases {
        let raw = crlf(&format!("Content-Type: {content_type}\n\n--{boundary}\n\nx\n--{boundary}--\n"));
        let message = parse(&raw);
        assert!(message.root().children().is_empty(), "{content_type}");
        assert!(message.anomalies().has_any(anomaly), "{content_type}");
    }
}

#[test]
fn a_delimiter_is_a_whole_line() {
    let raw = crlf(
        "Content-Type: multipart/mixed; boundary=BOUNDARY\n\n--BOUNDARY\nContent-Type: text/plain\n\nline\n\
         --BOUNDARYX not a delimiter\nsee --BOUNDARY here\n--BOUNDARY--\n",
    );
    let message = parse(&raw);
    assert_eq!(message.root().children().len(), 1);
    assert_eq!(
        message.root().children()[0].body(),
        b"line\r\n--BOUNDARYX not a delimiter\r\nsee --BOUNDARY here"
    );
}

#[test]
fn delimiters_may_have_trailing_blanks_bare_line_feeds_or_no_line_end() {
    let padded = b"Content-Type: multipart/mixed; boundary=B\n\n--B  \t\nContent-Type: text/plain\n\none\n--B\n\ntwo\n--B--  \n";
    let message = parse(padded);
    let bodies: Vec<&[u8]> = message.root().children().iter().map(|child| child.body()).collect();
    assert_eq!(bodies, [b"one".as_slice(), b"two"]);

    let unterminated = parse(b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\n\r\nx\r\n--B--");
    assert_eq!(unterminated.root().children()[0].body(), b"x");
    assert!(!unterminated.anomalies().has_any(MimeAnomalies::MISSING_CLOSE_DELIMITER));
}

#[test]
fn parts_may_be_empty() {
    let raw = crlf("Content-Type: multipart/mixed; boundary=B\n\n--B\n--B\n\n--B--\n");
    let message = parse(&raw);
    let bodies: Vec<&[u8]> = message.root().children().iter().map(|child| child.body()).collect();
    assert_eq!(bodies, [b"".as_slice(), b""]);
}

fn nested(depth: usize) -> Vec<u8> {
    let mut text = String::new();
    for i in 0..depth {
        let _ = write!(text, "Content-Type: multipart/mixed; boundary=b{i}\n\n--b{i}\n");
    }

    text.push_str("Content-Type: text/plain\n\ndeep\n");
    for i in (0..depth).rev() {
        let _ = writeln!(text, "--b{i}--");
    }

    crlf(&text)
}

#[test]
fn the_nesting_depth_is_limited() {
    let raw = nested(40);
    let shallow = MimeLimits { max_depth: 10, ..MimeLimits::default() };
    let cut = MimeMessage::parse_with(&raw, &shallow);
    assert!(cut.anomalies().has_any(MimeAnomalies::MAX_DEPTH_EXCEEDED));
    assert_eq!(cut.parts().map(|part| part.depth()).max(), Some(10));

    let deep = MimeLimits { max_depth: 64, ..MimeLimits::default() };
    let whole = MimeMessage::parse_with(&raw, &deep);
    assert_eq!(whole.anomalies(), MimeAnomalies::NONE);
    assert_eq!(whole.part_count(), 41);
}

#[test]
fn a_nesting_bomb_is_cut_whatever_depth_is_asked_for() {
    let (anomalies, parts) = finishes_within_a_minute(|| {
        let raw = nested(3000);
        let limits = MimeLimits { max_depth: usize::MAX, ..MimeLimits::default() };
        let message = MimeMessage::parse_with(&raw, &limits);
        (message.anomalies(), message.part_count())
    });
    assert!(anomalies.has_any(MimeAnomalies::MAX_DEPTH_EXCEEDED));
    assert_eq!(parts, 65);
}

#[test]
fn the_number_of_parts_is_limited() {
    let raw = crlf(&multipart("B", &["Content-Type: text/plain\n\nx"; 5000]));
    let limits = MimeLimits { max_parts: 50, ..MimeLimits::default() };
    let message = MimeMessage::parse_with(&raw, &limits);
    assert_eq!(message.part_count(), 50);
    assert_eq!(message.root().children().len(), 49);
    assert!(message.anomalies().has_any(MimeAnomalies::TOO_MANY_PARTS));
}

#[test]
fn a_nested_multipart_cannot_reuse_the_boundary_around_it() {
    let raw = crlf(&multipart("SAME", &["Content-Type: multipart/mixed; boundary=\"SAME\"\n\ninner stuff"]));
    let message = parse(&raw);
    assert!(message.anomalies().has_any(MimeAnomalies::DUPLICATE_BOUNDARY));
    assert_eq!(message.parts().map(|part| part.depth()).max(), Some(1));
}

#[test]
fn siblings_may_use_the_same_boundary() {
    let part = "Content-Type: multipart/mixed; boundary=IN\n\n--IN\n\nx\n--IN--";
    let raw = crlf(&multipart("OUT", &[part, part]));
    assert_eq!(parse(&raw).anomalies(), MimeAnomalies::NONE);
}

#[test]
fn a_transfer_encoding_is_ignored_on_a_multipart_and_respected_on_a_message() {
    let raw =
        crlf("Content-Type: multipart/mixed; boundary=B\nContent-Transfer-Encoding: base64\n\n--B\n\nx\n--B--\n");
    assert_eq!(parse(&raw).root().children().len(), 1);
    let raw = crlf("Content-Type: message/rfc822\nContent-Transfer-Encoding: base64\n\nRnJvbTogeA0K\n");
    assert!(parse(&raw).root().children().is_empty());
}

#[test]
fn encoded_bodies_are_decoded_on_request() {
    let text = "café 世界";
    let raw = crlf(&format!(
        "Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: base64\n\n{}\n",
        STANDARD.encode(text)
    ));
    let message = parse(&raw);
    assert_eq!(message.root().text(1000).text, text);
    assert_eq!(*message.root().decoded_body(), *text.as_bytes());
    assert_eq!(message.root().decoded_length(), text.len());
}

#[test]
fn text_is_decoded_with_the_charset_of_its_part_or_a_fallback() {
    let cases: [(&str, &[u8], &str, MimeAnomalies); 4] = [
        ("Content-Type: text/plain; charset=iso-8859-1", b"caf\xE9", "café", MimeAnomalies::NONE),
        ("Content-Type: text/plain; charset=x-bogus", b"c\xE9", "cé", MimeAnomalies::UNKNOWN_CHARSET),
        ("X-None: 1", "café".as_bytes(), "café", MimeAnomalies::NONE),
        ("Content-Type: text/plain; charset=shift_jis", b"\x93\xFA\x96\x7B", "日本", MimeAnomalies::NONE),
    ];
    for (header, body, expected, anomalies) in cases {
        let raw = with_body(&format!("{header}\r\n\r\n"), body);
        let decoded = parse(&raw).root().text(100);
        assert_eq!((decoded.text.as_ref(), decoded.anomalies), (expected, anomalies), "{header}");
    }
}

#[test]
fn text_cut_inside_a_character_does_not_end_in_a_replacement_character() {
    let raw = with_body("Content-Type: text/plain; charset=utf-8\r\n\r\n", "ab€d".as_bytes());
    let decoded = parse(&raw).root().text(4);
    assert!(decoded.truncated);
    assert_eq!(decoded.text, "ab");
}

#[test]
fn a_decoded_body_can_be_limited() {
    let raw = crlf(&format!(
        "Content-Type: application/octet-stream\nContent-Transfer-Encoding: base64\n\n{}\n",
        STANDARD.encode(vec![0; 5000])
    ));
    let message = parse(&raw);
    let mut decoded = Vec::new();
    assert!(message.root().decode_body_to(&mut decoded, 100).truncated);
    assert_eq!(decoded.len(), 100);
    assert_eq!(message.root().decoded_length(), 5000);
}

#[test]
fn attachments_are_told_apart_from_bodies_and_inline_files() {
    let raw = crlf(&multipart(
        "B",
        &[
            "Content-Type: image/png\nContent-ID: <logo@cid>\nContent-Disposition: inline; filename=logo.png\n\nPNG",
            "Content-Type: application/zip; name=\"x.zip\"\n\nZIP",
            "Content-Type: text/plain\nContent-Disposition: attachment; filename=n.txt\n\nTXT",
            "Content-Type: text/plain\n\nbody",
        ],
    ));
    let message = parse(&raw);
    let children = message.root().children();
    let attachments: Vec<bool> = children.iter().map(|part| part.is_attachment()).collect();
    assert_eq!(attachments, [false, true, true, false]);
    let names: Vec<_> = children.iter().map(|part| part.file_name()).collect();
    assert_eq!(names, [Some("logo.png"), Some("x.zip"), Some("n.txt"), None].map(|name| name.map(str::to_owned)));
    assert_eq!(children[0].content_id().as_deref(), Some("logo@cid"));
    assert_eq!(children[3].content_id(), None);
}

#[test]
fn header_anomalies_belong_to_their_part_and_to_the_message() {
    let message = parse(
        b"Content-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nBad line\r\nContent-Type: text/plain\r\n\r\nx\r\n--B--\r\n",
    );
    assert!(!message.root().anomalies().has_any(MimeAnomalies::MISSING_COLON));
    assert!(message.root().children()[0].anomalies().has_any(MimeAnomalies::MISSING_COLON));
    assert!(message.anomalies().has_any(MimeAnomalies::MISSING_COLON));
}

#[test]
fn lines_that_almost_match_the_delimiter_are_scanned_in_linear_time() {
    let children = finishes_within_a_minute(|| {
        let lines = format!("--{}b\n", "a".repeat(189)).repeat(20_000);
        let raw = crlf(&format!("Content-Type: multipart/mixed; boundary={}\n\n{lines}", "a".repeat(190)));
        parse(&raw).root().children().len()
    });
    assert_eq!(children, 0);
}

struct Node {
    content_type: String,
    charset: Option<&'static str>,
    encoding: ContentTransferEncoding,
    file_name: Option<String>,
    content_id: Option<String>,
    payload: Vec<u8>,
    boundary: Option<String>,
    children: Vec<Node>,
}

fn random_node(random: &mut Random, depth: usize, boundaries: &mut usize) -> Node {
    let mut node = Node {
        content_type: String::new(),
        charset: None,
        encoding: ContentTransferEncoding::SevenBit,
        file_name: None,
        content_id: None,
        payload: Vec::new(),
        boundary: None,
        children: Vec::new(),
    };
    if depth < 3 && random.chance(3) {
        *boundaries += 1;
        node.content_type = format!("multipart/{}", random.pick(&["mixed", "alternative", "related", "parallel"]));
        node.boundary = Some(format!("=_b{boundaries}_{}", random.below(1000)));
        node.children =
            (0..random.in_range(1..5)).map(|_| random_node(random, depth + 1, boundaries)).collect();
        return node;
    }

    let types = ["text/plain", "text/html", "application/octet-stream", "image/png", "application/pdf"];
    node.content_type = (*random.pick(&types)).to_owned();
    if node.content_type.starts_with("text/") {
        let encodings =
            [ContentTransferEncoding::SevenBit, ContentTransferEncoding::QuotedPrintable, ContentTransferEncoding::Base64];
        node.encoding = *random.pick(&encodings);
        node.charset = Some(*random.pick(&["utf-8", "iso-8859-1", "us-ascii"]));
        for _ in 0..random.below(8) {
            let length = random.below(90);
            let line = random.text("abcdefghij klmnop,.;:!?()<>@#", length);
            node.payload.extend_from_slice(line.as_bytes());
            node.payload.extend_from_slice(b"\r\n");
        }

        if node.charset == Some("iso-8859-1") {
            node.payload.extend_from_slice(b"caf\xE9");
            if node.encoding == ContentTransferEncoding::SevenBit {
                node.encoding = ContentTransferEncoding::QuotedPrintable;
            }
        }
    } else {
        node.encoding = ContentTransferEncoding::Base64;
        let length = random.below(400);
        node.payload = random.bytes(length);
        node.file_name = random.chance(2).then(|| format!("file{}.bin", random.below(100)));
        node.content_id = random.chance(3).then(|| format!("cid{}@example.com", random.below(1000)));
    }

    node
}

fn render(node: &Node, output: &mut Vec<u8>) {
    let mut fields = format!("Content-Type: {}", node.content_type);
    if let Some(boundary) = &node.boundary {
        output.extend_from_slice(format!("{fields}; boundary=\"{boundary}\"\r\n\r\npreamble\r\n").as_bytes());
        for child in &node.children {
            output.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
            render(child, output);
            output.extend_from_slice(b"\r\n");
        }

        output.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        return;
    }

    if let Some(charset) = node.charset {
        let _ = write!(fields, "; charset={charset}");
    }

    let _ = write!(fields, "\r\nContent-Transfer-Encoding: {}\r\n", node.encoding.token());
    if let Some(name) = &node.file_name {
        let _ = write!(fields, "Content-Disposition: attachment; filename=\"{name}\"\r\n");
    }

    if let Some(id) = &node.content_id {
        let _ = write!(fields, "Content-ID: <{id}>\r\n");
    }

    output.extend_from_slice(fields.as_bytes());
    output.extend_from_slice(b"\r\n");
    match node.encoding {
        ContentTransferEncoding::Base64 => {
            eggmail_mime::transfer_encoding::append_base64(output, &node.payload);
        }
        ContentTransferEncoding::QuotedPrintable => {
            eggmail_mime::transfer_encoding::append_quoted_printable(output, &node.payload);
        }
        _ => output.extend_from_slice(&node.payload),
    }
}

fn assert_same(node: &Node, part: &eggmail_mime::MimePart<'_>) {
    assert_eq!(part.content_type().mime_type(), node.content_type);
    assert_eq!(part.children().len(), node.children.len());
    assert_eq!(part.content_type().boundary(), node.boundary.as_deref());
    node.children.iter().zip(part.children()).for_each(|(child, parsed)| assert_same(child, parsed));
    if node.boundary.is_none() {
        assert_eq!(*part.decoded_body(), *node.payload);
        assert_eq!(part.file_name(), node.file_name);
        assert_eq!(part.content_id(), node.content_id);
        assert_eq!(part.content_type().charset().as_deref(), node.charset);
    }
}

#[test]
fn random_valid_trees_are_parsed_as_they_were_written() {
    let mut random = Random::new(5);
    for _ in 0..600 {
        let node = random_node(&mut random, 0, &mut 0);
        let mut raw = b"From: a@example.com\r\nSubject: random\r\nMIME-Version: 1.0\r\n".to_vec();
        render(&node, &mut raw);
        let message = parse(&raw);
        assert_eq!(message.anomalies(), MimeAnomalies::NONE, "{}", String::from_utf8_lossy(&raw));
        assert_same(&node, message.root());
    }
}
