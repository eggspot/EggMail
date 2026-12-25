use std::io::Read as _;

use flate2::read::DeflateDecoder;
use memchr::memmem;

const END_OF_DIRECTORY: &[u8; 4] = b"PK\x05\x06";
const DIRECTORY_ENTRY: &[u8; 4] = b"PK\x01\x02";
const LOCAL_ENTRY: &[u8; 4] = b"PK\x03\x04";
const LONGEST_COMMENT: usize = 65_535;
const END_BYTES: usize = 22;
const MOST_ENTRIES: usize = 4096;
const MOST_PARTS: usize = 200;
const LARGEST_PART: usize = 4 * 1024 * 1024;

pub fn is_office_file(file_name: &str) -> bool {
    let extension = file_name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    matches!(extension.as_str(), "docx" | "docm" | "xlsx" | "xlsm" | "pptx" | "pptm" | "odt" | "ods" | "odp")
}

pub struct OfficeTexts {
    left_to_unpack: usize,
}

impl OfficeTexts {
    pub fn new(most_unpacked_bytes: usize) -> Self {
        Self { left_to_unpack: most_unpacked_bytes }
    }

    pub fn text_of(&mut self, file: &[u8], max_bytes: usize) -> String {
        let mut text = String::new();
        let entries = entries_of(file).unwrap_or_default();
        for entry in entries.iter().filter(|entry| holds_text(entry.name)).take(MOST_PARTS) {
            if text.len() >= max_bytes || self.left_to_unpack == 0 {
                break;
            }

            if let Some(xml) = entry.content(file, LARGEST_PART.min(self.left_to_unpack)) {
                self.left_to_unpack -= xml.len();
                append_text(&mut text, &String::from_utf8_lossy(&xml), max_bytes);
            }
        }

        text
    }
}

fn holds_text(name: &str) -> bool {
    let is_numbered = |start: &str| name.strip_prefix(start).is_some_and(|rest| rest.ends_with(".xml"));
    matches!(name, "word/document.xml" | "xl/sharedStrings.xml" | "content.xml")
        || is_numbered("ppt/slides/slide")
        || is_numbered("xl/worksheets/sheet")
}

struct Entry<'f> {
    name: &'f str,
    is_deflated: bool,
    compressed: usize,
    offset: usize,
}

impl Entry<'_> {
    fn content(&self, file: &[u8], max_bytes: usize) -> Option<Vec<u8>> {
        let local = file.get(self.offset..)?;
        if !local.starts_with(LOCAL_ENTRY) {
            return None;
        }

        let start = 30 + usize::from(short_at(local, 26)?) + usize::from(short_at(local, 28)?);
        let data = local.get(start..start.checked_add(self.compressed)?)?;
        let mut content = Vec::new();
        if self.is_deflated {
            let is_whole = DeflateDecoder::new(data).take(max_bytes as u64).read_to_end(&mut content).is_ok();
            if !is_whole && content.is_empty() {
                return None;
            }
        } else {
            content.extend_from_slice(&data[..data.len().min(max_bytes)]);
        }

        Some(content)
    }
}

fn entries_of(file: &[u8]) -> Option<Vec<Entry<'_>>> {
    let tail = file.len().saturating_sub(LONGEST_COMMENT + END_BYTES);
    let end = tail + memmem::rfind(&file[tail..], END_OF_DIRECTORY)?;
    let count = usize::from(short_at(file, end + 10)?).min(MOST_ENTRIES);
    let mut position = usize::try_from(long_at(file, end + 16)?).ok()?;
    let mut entries = Vec::new();
    for _ in 0..count {
        let header = file.get(position..)?;
        if !header.starts_with(DIRECTORY_ENTRY) {
            break;
        }

        let (name_length, extra, comment) = (short_at(header, 28)?, short_at(header, 30)?, short_at(header, 32)?);
        let name = header.get(46..46 + usize::from(name_length))?;
        let method = short_at(header, 10)?;
        if let (Ok(name), 0 | 8) = (std::str::from_utf8(name), method) {
            entries.push(Entry {
                name,
                is_deflated: method == 8,
                compressed: usize::try_from(long_at(header, 20)?).ok()?,
                offset: usize::try_from(long_at(header, 42)?).ok()?,
            });
        }

        position += 46 + usize::from(name_length) + usize::from(extra) + usize::from(comment);
    }

    Some(entries)
}

fn short_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn long_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn append_text(output: &mut String, xml: &str, max_bytes: usize) {
    let mut rest = xml;
    while let Some(start) = rest.find('<') {
        append_plain(output, &rest[..start]);
        let Some(length) = rest[start..].find('>') else {
            return;
        };
        let tag = &rest[start + 1..start + length];
        if ends_a_word(tag) && !output.ends_with(' ') {
            output.push(' ');
        }

        rest = &rest[start + length + 1..];
        if output.len() >= max_bytes {
            return;
        }
    }

    append_plain(output, rest);
}

fn ends_a_word(tag: &str) -> bool {
    let name = tag.trim_start_matches('/').split([' ', '/', '\t', '\r', '\n']).next().unwrap_or_default();
    let local = name.rsplit(':').next().unwrap_or_default();
    matches!(local, "p" | "tab" | "br" | "si" | "c" | "v" | "h" | "table-cell" | "s" | "line-break" | "is")
}

fn append_plain(output: &mut String, text: &str) {
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        output.push_str(&rest[..start]);
        let entity = &rest[start + 1..];
        let end = entity.find(';').filter(|end| *end <= 10);
        let Some(end) = end else {
            output.push('&');
            rest = entity;
            continue;
        };
        output.extend(character_of(&entity[..end]));
        rest = &entity[end + 1..];
    }

    output.push_str(rest);
}

fn character_of(entity: &str) -> Option<char> {
    match entity {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let number = entity.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)
        }
    }
}
