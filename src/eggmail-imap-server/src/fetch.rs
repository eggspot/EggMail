#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::ops::Range;

use eggmail_mime::structure::find_part;
use eggmail_mime::{HeaderList, MimeMessage, MimePart};

use crate::command::{ContentItem, Partial, SectionText};

pub(crate) fn part_range(message: &MimeMessage<'_>, part: &str) -> Option<Range<usize>> {
    let part = find_part(message, part)?;
    let start = part.offset() + part.headers().body_offset();
    Some(start..start + part.body().len())
}

pub(crate) fn section<'a>(message: &MimeMessage<'a>, item: &ContentItem) -> Option<Cow<'a, [u8]>> {
    if item.part.is_empty() {
        return section_of(message.root(), &item.text);
    }

    let part = find_part(message, &item.part)?;
    match &item.text {
        SectionText::Everything => Some(Cow::Borrowed(part.body())),
        SectionText::MimeHeader => Some(Cow::Borrowed(header_of(part.headers()))),
        text if part.is_embedded_message() => section_of(part.children().first()?, text),
        _ => None,
    }
}

fn section_of<'a>(message: &MimePart<'a>, text: &SectionText) -> Option<Cow<'a, [u8]>> {
    match text {
        SectionText::Everything => Some(Cow::Borrowed(message.raw())),
        SectionText::Text => Some(Cow::Borrowed(message.body())),
        SectionText::MimeHeader => None,
        SectionText::Header | SectionText::Fields { .. } => header_section(message.headers(), text),
    }
}

pub(crate) fn header_section<'a>(headers: &HeaderList<'a>, text: &SectionText) -> Option<Cow<'a, [u8]>> {
    match text {
        SectionText::Header => Some(Cow::Borrowed(header_of(headers))),
        SectionText::Fields { names, is_excluding } => Some(Cow::Owned(fields_of(headers, names, *is_excluding))),
        _ => None,
    }
}

fn header_of<'a>(headers: &HeaderList<'a>) -> &'a [u8] {
    &headers.data()[..headers.body_offset()]
}

fn fields_of(headers: &HeaderList<'_>, names: &[String], is_excluding: bool) -> Vec<u8> {
    let mut fields = Vec::new();
    for header in headers.iter() {
        let is_named = names.iter().any(|name| header.name_is(name));
        if is_named != is_excluding {
            fields.extend_from_slice(header.raw());
            fields.extend_from_slice(b"\r\n");
        }
    }

    fields.extend_from_slice(b"\r\n");
    fields
}

pub(crate) fn partial_range(length: usize, partial: Option<Partial>) -> Range<usize> {
    let Some(partial) = partial else {
        return 0..length;
    };
    let start = (partial.start as usize).min(length);
    start..start.saturating_add(partial.length as usize).min(length)
}
