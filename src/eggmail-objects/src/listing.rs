use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::bucket::{ObjectPage, ObjectSummary};

#[derive(Default)]
struct Entry {
    key: Option<String>,
    modified_at: Option<OffsetDateTime>,
    size: Option<u64>,
}

pub(crate) fn read_page(document: &[u8]) -> Option<ObjectPage> {
    let mut objects = Vec::new();
    let mut entry = Entry::default();
    let mut next = None;
    let mut is_truncated = false;
    let mut has_result = false;
    for (path, text) in elements_of(document)? {
        let path: Vec<_> = path.iter().map(String::as_str).collect();
        match path.as_slice() {
            ["ListBucketResult"] => has_result = true,
            ["ListBucketResult", "IsTruncated"] => is_truncated = text == "true",
            ["ListBucketResult", "NextContinuationToken"] => next = Some(text),
            ["ListBucketResult", "Contents", "Key"] => entry.key = Some(text),
            ["ListBucketResult", "Contents", "LastModified"] => {
                entry.modified_at = Some(OffsetDateTime::parse(&text, &Rfc3339).ok()?);
            }
            ["ListBucketResult", "Contents", "Size"] => entry.size = Some(text.parse().ok()?),
            ["ListBucketResult", "Contents"] => {
                let Entry { key, modified_at, size } = std::mem::take(&mut entry);
                objects.push(ObjectSummary { key: key?, modified_at: modified_at?, size: size? });
            }
            _ => {}
        }
    }

    let next = next.filter(|_| is_truncated);
    (has_result && next.is_some() == is_truncated).then_some(ObjectPage { objects, next })
}

pub(crate) fn error_code(document: &[u8]) -> Option<String> {
    let elements = elements_of(document)?;
    elements.into_iter().find(|(path, _)| path == &["Error", "Code"]).map(|(_, text)| text)
}

fn elements_of(document: &[u8]) -> Option<Vec<(Vec<String>, String)>> {
    let mut reader = Reader::from_str(std::str::from_utf8(document).ok()?);
    let mut path: Vec<String> = Vec::new();
    let mut texts: Vec<String> = Vec::new();
    let mut finished = Vec::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(tag) => {
                path.push(tag.local_name().as_ref().to_owned());
                texts.push(String::new());
            }
            Event::End(_) => {
                finished.push((path.clone(), texts.pop()?));
                path.pop();
            }
            Event::Text(text) => append(&mut texts, &text.xml10_content()),
            Event::GeneralRef(reference) => {
                let character = match reference.resolve_char_ref().ok()? {
                    Some(character) => character.to_string(),
                    None => resolve_predefined_entity(&reference)?.to_owned(),
                };
                append(&mut texts, &character);
            }
            Event::DocType(_) => return None,
            Event::Eof => return path.is_empty().then_some(finished),
            _ => {}
        }
    }
}

fn append(texts: &mut [String], text: &str) {
    if let Some(open) = texts.last_mut() {
        open.push_str(text);
    }
}
