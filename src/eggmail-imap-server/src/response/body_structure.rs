use std::borrow::Cow;
use std::fmt::Write;

use eggmail_mime::PartStructure;
use eggmail_mime::structure::MessageEnvelope;

use super::envelope::{append_encoded, append_envelope};
use super::{append_optional, append_text};

const EMPTY_TEXT: &[u8] = b"(\"TEXT\" \"PLAIN\" NIL NIL NIL \"7BIT\" 0 0)";

pub(crate) fn append_body_structure(output: &mut Vec<u8>, part: &PartStructure, is_extensible: bool) {
    output.push(b'(');
    if is_multipart(part) {
        append_multipart(output, part, is_extensible);
    } else {
        append_single(output, part, is_extensible);
    }

    output.push(b')');
}

fn is_multipart(part: &PartStructure) -> bool {
    part.media_type.eq_ignore_ascii_case("multipart")
}

fn is_message(part: &PartStructure) -> bool {
    part.media_type.eq_ignore_ascii_case("message") && part.subtype.eq_ignore_ascii_case("rfc822")
}

fn append_multipart(output: &mut Vec<u8>, part: &PartStructure, is_extensible: bool) {
    if part.children.is_empty() {
        output.extend_from_slice(EMPTY_TEXT);
    }

    for child in &part.children {
        append_body_structure(output, child, is_extensible);
    }

    output.push(b' ');
    append_text(output, &part.subtype.to_ascii_uppercase());
    if is_extensible {
        output.push(b' ');
        append_parameters(output, &part.parameters);
        append_shared_extensions(output, part);
    }
}

fn append_single(output: &mut Vec<u8>, part: &PartStructure, is_extensible: bool) {
    append_text(output, &part.media_type.to_ascii_uppercase());
    output.push(b' ');
    append_text(output, &part.subtype.to_ascii_uppercase());
    output.push(b' ');
    append_parameters(output, &part.parameters);
    output.push(b' ');
    append_optional(output, part.content_id.as_deref());
    output.push(b' ');
    append_encoded(output, part.description.as_deref());
    output.push(b' ');
    append_text(output, &part.encoding.to_ascii_uppercase());
    append_number(output, part.size);
    let is_message = is_message(part);
    if is_message {
        output.push(b' ');
        append_envelope(output, part.envelope.as_deref().unwrap_or(&MessageEnvelope::default()));
        output.push(b' ');
        match part.children.first() {
            Some(child) => append_body_structure(output, child, is_extensible),
            None => output.extend_from_slice(EMPTY_TEXT),
        }
    }

    if is_message || part.media_type.eq_ignore_ascii_case("text") {
        append_number(output, part.lines.unwrap_or_default());
    }

    if is_extensible {
        output.push(b' ');
        append_optional(output, part.md5.as_deref());
        append_shared_extensions(output, part);
    }
}

fn append_number(output: &mut Vec<u8>, number: usize) {
    output.extend_from_slice(format!(" {number}").as_bytes());
}

fn append_shared_extensions(output: &mut Vec<u8>, part: &PartStructure) {
    output.push(b' ');
    match &part.disposition {
        Some(disposition) => {
            output.push(b'(');
            append_text(output, &disposition.kind.to_ascii_uppercase());
            output.push(b' ');
            append_parameters(output, &disposition.parameters);
            output.push(b')');
        }
        None => output.extend_from_slice(b"NIL"),
    }

    output.push(b' ');
    append_languages(output, &part.language);
    output.push(b' ');
    append_optional(output, part.location.as_deref());
}

fn append_languages(output: &mut Vec<u8>, languages: &[String]) {
    if languages.is_empty() {
        output.extend_from_slice(b"NIL");
        return;
    }

    output.push(b'(');
    append_separated(output, languages.iter().map(|language| Cow::Borrowed(language.as_str())));
    output.push(b')');
}

fn append_parameters(output: &mut Vec<u8>, parameters: &[(String, String)]) {
    if parameters.is_empty() {
        output.extend_from_slice(b"NIL");
        return;
    }

    let texts = parameters.iter().flat_map(|(name, value)| {
        let name = name.to_ascii_uppercase();
        if value.is_ascii() {
            [Cow::Owned(name), Cow::Borrowed(value.as_str())]
        } else {
            [Cow::Owned(format!("{name}*")), Cow::Owned(percent_encoded(value))]
        }
    });
    output.push(b'(');
    append_separated(output, texts);
    output.push(b')');
}

fn append_separated<'t>(output: &mut Vec<u8>, texts: impl Iterator<Item = Cow<'t, str>>) {
    for (position, text) in texts.enumerate() {
        if position > 0 {
            output.push(b' ');
        }

        append_text(output, &text);
    }
}

fn percent_encoded(value: &str) -> String {
    let mut encoded = "utf-8''".to_owned();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }

    encoded
}
