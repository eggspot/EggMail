use std::borrow::Cow;

use eggmail_mime::AddressEntry;
use eggmail_mime::encoded_words::{encode_words, requires_encoding};
use eggmail_mime::structure::MessageEnvelope;

use super::{append_optional, append_text};

pub(crate) fn append_envelope(output: &mut Vec<u8>, envelope: &MessageEnvelope) {
    let addresses = &envelope.addresses;
    output.push(b'(');
    append_optional(output, envelope.date.as_deref());
    output.push(b' ');
    append_encoded(output, envelope.subject.as_deref());
    let lists = [
        addresses.from.as_slice(),
        first_given(&addresses.sender, &addresses.from),
        first_given(&addresses.reply_to, &addresses.from),
        &addresses.to,
        &addresses.cc,
        &addresses.bcc,
    ];
    for list in lists {
        output.push(b' ');
        append_addresses(output, list);
    }

    for id in [&envelope.in_reply_to, &envelope.message_id] {
        output.push(b' ');
        append_optional(output, id.as_deref());
    }

    output.push(b')');
}

fn first_given<'e>(own: &'e [AddressEntry], from: &'e [AddressEntry]) -> &'e [AddressEntry] {
    if own.is_empty() { from } else { own }
}

pub(super) fn append_encoded(output: &mut Vec<u8>, text: Option<&str>) {
    append_optional(output, text.map(encoded).as_deref());
}

fn encoded(text: &str) -> Cow<'_, str> {
    if requires_encoding(text) { Cow::Owned(encode_words(text)) } else { Cow::Borrowed(text) }
}

fn append_addresses(output: &mut Vec<u8>, entries: &[AddressEntry]) {
    if entries.is_empty() {
        output.extend_from_slice(b"NIL");
        return;
    }

    output.push(b'(');
    for entry in entries {
        let (local_part, domain) = entry.address.rsplit_once('@').unwrap_or((&entry.address, ""));
        output.push(b'(');
        append_encoded(output, entry.name.as_deref());
        output.extend_from_slice(b" NIL ");
        append_text(output, local_part);
        output.push(b' ');
        append_text(output, domain);
        output.push(b')');
    }

    output.push(b')');
}
