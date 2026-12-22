use eggmail_mime::inspection::has_utf8_headers;
use eggmail_mime::{HeaderList, MessageHeaderEditor, MimeAnomalies, MimeError};

use crate::support::{SIMPLE_MESSAGE, crlf, latin1, text_of};

type EditResult = Result<(), MimeError>;

const ORIGINAL: &str =
    "From: a@example.com\nSubject: one\n  folded\nX-Dup: 1\nx-dup: 2\nTo: b@example.net\n\nbody line 1\nbody line 2\n";

fn edit(message: &[u8], change: impl FnOnce(&mut MessageHeaderEditor<'_>) -> EditResult) -> String {
    let mut editor = MessageHeaderEditor::new(message);
    change(&mut editor).expect("a valid edit");
    text_of(&editor.to_bytes())
}

fn edit_original(change: impl FnOnce(&mut MessageHeaderEditor<'_>) -> EditResult) -> String {
    edit(&crlf(ORIGINAL), change)
}

#[test]
fn no_edit_gives_identical_bytes() {
    let original = crlf(ORIGINAL);
    assert_eq!(MessageHeaderEditor::new(&original).to_bytes(), original);
}

#[test]
fn each_prepended_header_goes_on_top() {
    let result = edit_original(|editor| {
        editor.prepend("Received", "from x by y", false)?.prepend("Return-Path", "<a@example.com>", false)?;
        Ok(())
    });
    assert!(result.starts_with("Return-Path: <a@example.com>\r\nReceived: from x by y\r\nFrom: a@example.com\r\n"));
    assert!(result.ends_with("\r\n\r\nbody line 1\r\nbody line 2\r\n"));
}

#[test]
fn body_bytes_are_copied_as_they_are() {
    let body = [0, 1, 2, 0xFF, b'\r', b'\n', b'\n', 0x80, b'\r'];
    let message = [b"From: a@b.example\r\n\r\n".as_slice(), &body].concat();
    let mut editor = MessageHeaderEditor::new(&message);
    editor.prepend_received("x").expect("a valid value");
    assert!(editor.to_bytes().ends_with(&body));
}

#[test]
fn a_long_prepended_value_is_folded() {
    let result = edit_original(|editor| {
        editor.prepend_received(
            "from mail.example.com (mail.example.com [192.0.2.1]) by mx.example.net with ESMTPS id abcdef123456 \
             for <user@example.net>; Mon, 05 Oct 2026 14:03:09 +0000",
        )?;
        Ok(())
    });
    let lines: Vec<&str> = result.lines().take(4).collect();
    assert!(lines.iter().all(|line| line.len() <= 78), "{result}");
    assert!(lines[1].starts_with(' '), "{result}");
}

#[test]
fn removing_a_header_drops_every_occurrence_and_keeps_the_rest_byte_exact() {
    let result = edit_original(|editor| {
        editor.remove("X-DUP")?.remove("Nope")?;
        Ok(())
    });
    assert_eq!(result, text_of(&crlf(&ORIGINAL.replace("X-Dup: 1\nx-dup: 2\n", ""))));
}

#[test]
fn replacing_a_header_keeps_its_place_and_drops_later_duplicates() {
    let result = edit_original(|editor| {
        editor.replace("x-dup", "only", false)?;
        Ok(())
    });
    assert_eq!(result, text_of(&crlf(&ORIGINAL.replace("X-Dup: 1\nx-dup: 2\n", "x-dup: only\n"))));
}

#[test]
fn a_replaced_header_that_was_missing_and_an_appended_one_go_before_the_empty_line() {
    let result = edit_original(|editor| {
        editor.append("X-Last", "1", false)?.replace("X-New", "v", false)?;
        Ok(())
    });
    assert!(result.contains("To: b@example.net\r\nX-New: v\r\nX-Last: 1\r\n\r\nbody line 1"), "{result}");
}

#[test]
fn the_last_rule_for_a_name_wins() {
    let removed = edit_original(|editor| {
        editor.replace("X-Dup", "v", false)?.remove("x-dup")?;
        Ok(())
    });
    assert!(!removed.to_lowercase().contains("x-dup"));
    let replaced = edit_original(|editor| {
        editor.remove("x-dup")?.replace("X-Dup", "v", false)?;
        Ok(())
    });
    assert!(replaced.contains("X-Dup: v\r\n"));
}

#[test]
fn a_header_block_without_an_empty_line_gets_one() {
    let prepend = |editor: &mut MessageHeaderEditor<'_>| {
        editor.prepend("X", "1", false)?;
        Ok(())
    };
    assert_eq!(
        edit(b"From: a@b.example\r\nSubject: s", prepend),
        "X: 1\r\nFrom: a@b.example\r\nSubject: s\r\n\r\n"
    );
    assert_eq!(edit(b"", prepend), "X: 1\r\n\r\n");
    assert_eq!(
        edit(b"From: a@b.example\nSubject: s\n\nbody\n", prepend),
        "X: 1\r\nFrom: a@b.example\nSubject: s\n\nbody\n"
    );
}

#[test]
fn headers_beyond_the_parse_limit_are_edited_too() {
    let secrets: String = (0..5000).map(|i| format!("X-Bcc: secret{i}\r\n")).collect();
    let message = secrets + "Bcc: late@example.com\r\n\r\nbody";
    let result = edit(message.as_bytes(), |editor| {
        editor.remove("Bcc")?.remove("X-Bcc")?;
        Ok(())
    });
    assert_eq!(result, "\r\nbody");
}

#[test]
fn malformed_lines_are_kept() {
    let result = edit(b"junk\r\nFrom: a@b.example\r\n\r\nx", |editor| {
        editor.remove("From")?;
        Ok(())
    });
    assert_eq!(result, "junk\r\n\r\nx");
}

#[test]
fn an_editor_can_be_written_more_than_once() {
    let original = crlf(ORIGINAL);
    let mut editor = MessageHeaderEditor::new(&original);
    editor.replace("X-Dup", "v", false).and_then(|editor| editor.prepend("A", "1", false)).expect("valid edits");
    assert_eq!(editor.to_bytes(), editor.to_bytes());
}

#[test]
fn a_prefolded_raw_field_is_written_as_it_is() {
    let signature = "DKIM-Signature: v=1; a=rsa-sha256; d=example.com;\r\n\ts=sel; h=from:to;\r\n\tb=AAAA\r\n";
    let result = edit_original(|editor| {
        editor.prepend_raw(signature.as_bytes())?;
        Ok(())
    });
    assert!(result.starts_with(&format!("{signature}From: a@example.com")));
    assert_eq!(HeaderList::parse(result.as_bytes()).anomalies(), MimeAnomalies::NONE);
}

#[test]
fn a_raw_field_must_be_exactly_one_field() {
    let cases = [
        "X: a\r\nBcc: e@example.com\r\n",
        "X: a\n",
        "X: a",
        "X: a\r\n\r\n",
        "X: a\r\n\r\nbody\r\n",
        "X: a\rb\r\n",
        "X: a\0b\r\n",
        "no colon\r\n",
        ": empty name\r\n",
        "Bad Name: v\r\n",
        "",
    ];
    let original = crlf(ORIGINAL);
    for raw in cases {
        let mut editor = MessageHeaderEditor::new(&original);
        assert!(editor.prepend_raw(latin1(raw)).is_err(), "{raw:?}");
        assert!(editor.append_raw(latin1(raw)).is_err(), "{raw:?}");
        assert_eq!(editor.to_bytes(), original, "{raw:?}");
    }
}

#[test]
fn every_method_refuses_an_injected_header_and_records_nothing() {
    let cases = [
        ("X-A", "v\r\nBcc: e@example.com"),
        ("X-A", "v\nBcc: e"),
        ("X-A", "v\rBcc: e"),
        ("X-A", "v\0"),
        ("X-A\r\nBcc", "v"),
        ("X A", "v"),
        ("X-A", "café"),
    ];
    let original = crlf(ORIGINAL);
    for (name, value) in cases {
        let mut editor = MessageHeaderEditor::new(&original);
        assert!(matches!(editor.prepend(name, value, false), Err(MimeError::HeaderInjection(_))), "{name:?}");
        assert!(matches!(editor.append(name, value, false), Err(MimeError::HeaderInjection(_))), "{name:?}");
        assert!(matches!(editor.replace(name, value, false), Err(MimeError::HeaderInjection(_))), "{name:?}");
        assert_eq!(editor.to_bytes(), original, "{name:?}");
    }

    assert!(MessageHeaderEditor::new(&original).remove("a\r\nb").is_err());
}

#[test]
fn a_utf8_value_is_written_when_allowed() {
    let result = edit_original(|editor| {
        editor.prepend("X-A", "café", true)?;
        Ok(())
    });
    assert!(result.starts_with("X-A: café\r\n"));
    assert!(has_utf8_headers(result.as_bytes()));
}

#[test]
fn trace_headers_are_written_in_the_order_receivers_expect() {
    let result = edit(&crlf(SIMPLE_MESSAGE), |editor| {
        editor
            .prepend_authentication_results("mx.example.net; dkim=pass")?
            .prepend_received("from a by b")?
            .prepend_return_path("a@example.com")?;
        Ok(())
    });
    let expected = "Return-Path: <a@example.com>\r\nReceived: from a by b\r\n\
                    Authentication-Results: mx.example.net; dkim=pass\r\nFrom:";
    assert!(result.starts_with(expected), "{result}");
}
