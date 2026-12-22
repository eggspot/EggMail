use eggmail_mime::version::MimeVersion;
use eggmail_mime::{ContentDisposition, ContentTransferEncoding, ContentType, MimeAnomalies, MimeLimits};

use crate::support::{crlf, parse};

fn disposition(value: &str) -> Option<ContentDisposition> {
    ContentDisposition::parse(value, &MimeLimits::default())
}

#[test]
fn a_content_type_is_read_with_its_parameters() {
    let content_type = ContentType::parse("Text/HTML; charset=\"UTF-8\"; format=flowed");
    assert_eq!((content_type.media_type(), content_type.subtype()), ("text", "html"));
    assert_eq!(content_type.charset().as_deref(), Some("utf-8"));
    assert_eq!(content_type.parameters().get("FORMAT"), Some("flowed"));
    assert!(content_type.is_text());
    assert!(content_type.matches("TEXT", "*"));
}

#[test]
fn an_empty_content_type_is_plain_text_and_an_invalid_one_is_binary() {
    assert_eq!(ContentType::parse("  ").mime_type(), "text/plain");
    for value in ["garbage", "text/", "/plain", "text plain", ";charset=x"] {
        let content_type = ContentType::parse(value);
        assert_eq!(content_type.mime_type(), "application/octet-stream", "{value}");
        assert!(content_type.anomalies().has_any(MimeAnomalies::INVALID_CONTENT_TYPE), "{value}");
    }
}

#[test]
fn comments_are_ignored() {
    let content_type = ContentType::parse("multipart/mixed (a comment (nested)); boundary=abc (another)");
    assert_eq!(content_type.mime_type(), "multipart/mixed");
    assert_eq!(content_type.boundary(), Some("abc"));
    let deep = format!("text/plain {}x", "(".repeat(100_000));
    assert_eq!(ContentType::parse(&deep).mime_type(), "text/plain");
}

#[test]
fn names_are_read_from_quotes_encoded_words_and_rfc_2231_sections() {
    let cases = [
        ("name=\"a \\\"quoted\\\" \\\\ name\"", "a \"quoted\" \\ name"),
        ("name=\"=?utf-8?B?Y2Fmw6kudHh0?=\"", "café.txt"),
        ("name*=utf-8'en'caf%C3%A9%20menu.txt", "café menu.txt"),
        ("name*1=\"-two\"; name*0=\"one\"; name*2*=%5Bthree%5D", "one-two[three]"),
        ("name*0*=iso-8859-1''caf%E9; name*1*=%20menu.txt", "café menu.txt"),
        ("name=\"fallback.txt\"; name*=utf-8''real%E2%98%83.txt", "real☃.txt"),
        ("name*0=a; name*2=c", "a"),
        ("name*=x-nonsense''caf%C3%A9", "café"),
        ("name=a/b=c", "a/b=c"),
    ];
    for (parameters, name) in cases {
        let content_type = ContentType::parse(&format!("application/x; {parameters}"));
        assert_eq!(content_type.name(), Some(name), "{parameters}");
        assert_eq!(content_type.parameters().len(), 1, "{parameters}");
    }
}

#[test]
fn the_charset_and_language_of_an_extended_parameter_are_kept() {
    let content_type = ContentType::parse("application/x; name*=UTF-8'en'x");
    let parameter = content_type.parameters().iter().next().expect("one parameter");
    assert_eq!((parameter.charset.as_deref(), parameter.language.as_deref()), (Some("utf-8"), Some("en")));
}

#[test]
fn irregular_parameters_are_noted() {
    let cases = [
        ("application/x; name*0=a; name*2=c", MimeAnomalies::INVALID_PARAMETER_CONTINUATION),
        ("application/x; name*=x-nonsense''abc", MimeAnomalies::UNKNOWN_CHARSET),
    ];
    for (value, expected) in cases {
        assert_eq!(ContentType::parse(value).anomalies(), expected, "{value}");
    }
}

#[test]
fn a_huge_section_number_is_part_of_the_name() {
    let content_type = ContentType::parse("application/x; name*999999999=a");
    let names: Vec<_> = content_type.parameters().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["name*999999999"]);
}

#[test]
fn the_number_of_parameters_is_limited() {
    let value: String = (0..500).map(|i| format!("; p{i}=v")).collect();
    let limits = MimeLimits { max_parameters: 10, ..MimeLimits::default() };
    let content_type = ContentType::parse_with(&format!("text/plain{value}"), &limits);
    assert_eq!(content_type.parameters().len(), 10);
    assert!(content_type.anomalies().has_any(MimeAnomalies::TOO_MANY_PARAMETERS));
}

#[test]
fn garbage_between_parameters_is_skipped() {
    let content_type = ContentType::parse("text/plain;;; ; charset=utf-8; =novalue; junk; boundary");
    assert_eq!(content_type.charset().as_deref(), Some("utf-8"));
    assert_eq!(content_type.parameters().len(), 1);
}

#[test]
fn a_content_type_is_written_back_as_a_header_value() {
    assert_eq!(ContentType::new("Application", "PDF").map(|t| t.to_string()).as_deref(), Ok("application/pdf"));
    let named = "application/pdf; name=\"my file.pdf\"";
    assert_eq!(ContentType::parse(named).to_string(), named);
    assert!(ContentType::new("te xt", "plain").is_err());
}

#[test]
fn a_disposition_has_a_file_name_and_a_size() {
    let attachment = disposition("Attachment; filename=\"report.pdf\"; size=12345").expect("a disposition");
    assert!(attachment.is_attachment() && !attachment.is_inline());
    assert_eq!((attachment.file_name(), attachment.size()), (Some("report.pdf"), Some(12345)));
    let inline = disposition("inline; filename*=UTF-8''%E2%82%AC%20rates.txt").expect("a disposition");
    assert!(inline.is_inline());
    assert_eq!(inline.file_name(), Some("€ rates.txt"));
    for value in ["", "   ", ";filename=x"] {
        assert_eq!(disposition(value), None, "{value:?}");
    }
}

#[test]
fn transfer_encodings_are_read_in_any_case_with_comments() {
    let cases = [
        ("7bit", ContentTransferEncoding::SevenBit),
        ("8BIT", ContentTransferEncoding::EightBit),
        ("binary", ContentTransferEncoding::Binary),
        (" Base64 ", ContentTransferEncoding::Base64),
        ("quoted-printable", ContentTransferEncoding::QuotedPrintable),
        ("Quoted-Printable (comment)", ContentTransferEncoding::QuotedPrintable),
        ("", ContentTransferEncoding::SevenBit),
        ("x-uuencode", ContentTransferEncoding::Unknown),
    ];
    for (value, expected) in cases {
        assert_eq!(ContentTransferEncoding::parse(value), expected, "{value}");
        let raw = crlf(&format!("Content-Transfer-Encoding: {value}\n\nbody"));
        assert_eq!(parse(&raw).root().transfer_encoding(), expected, "{value}");
    }

    assert_eq!(ContentTransferEncoding::Base64.token(), "base64");
    assert_eq!(ContentTransferEncoding::Unknown.token(), "7bit");
}

#[test]
fn mime_versions_are_read_with_comments_and_blanks() {
    let cases = [
        ("1.0", 1, 0),
        (" 1.0 ", 1, 0),
        ("1.0 (Generated by Mailer)", 1, 0),
        ("(c) 1 . 0", 1, 0),
        ("2.1", 2, 1),
        ("1.00", 1, 0),
    ];
    for (value, major, minor) in cases {
        let version = MimeVersion::parse(value).expect(value);
        assert_eq!(version, MimeVersion { major, minor }, "{value}");
        assert_eq!(version.is_supported(), major == 1, "{value}");
    }

    for value in ["", "1", "1.", ".0", "1.0.1", "one.zero", "99999.0", "1.0 trailing"] {
        assert_eq!(MimeVersion::parse(value), None, "{value}");
    }

    assert_eq!(MimeVersion::V1_0.to_string(), "1.0");
}
