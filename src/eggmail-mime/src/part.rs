use std::borrow::Cow;

use memchr::memmem;

use crate::anomalies::MimeAnomalies;
use crate::charsets;
use crate::content_type::{ContentDisposition, ContentType};
use crate::header_list::{HeaderList, is_blank};
use crate::header_names::HeaderId;
use crate::limits::MimeLimits;
use crate::transfer_encoding::{ContentTransferEncoding, DecodeResult, decode_to, decoded_length};

const MAX_CONTENT_ID_BYTES: usize = 1024;
const MAX_TRANSFER_ENCODING_BYTES: usize = 256;

#[derive(Debug, Clone)]
pub struct MimePart<'a> {
    limits: MimeLimits,
    depth: usize,
    offset: usize,
    headers: HeaderList<'a>,
    content_type: ContentType,
    transfer_encoding: ContentTransferEncoding,
    anomalies: MimeAnomalies,
    preamble: &'a [u8],
    epilogue: &'a [u8],
    children: Vec<MimePart<'a>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText<'a> {
    pub text: Cow<'a, str>,
    pub truncated: bool,
    pub anomalies: MimeAnomalies,
}

impl<'a> MimePart<'a> {
    pub fn depth(&self) -> usize {
        self.depth
    }

    pub fn offset(&self) -> usize {
        self.offset
    }

    pub fn end(&self) -> usize {
        self.offset + self.raw().len()
    }

    pub fn headers(&self) -> &HeaderList<'a> {
        &self.headers
    }

    pub fn content_type(&self) -> &ContentType {
        &self.content_type
    }

    pub fn transfer_encoding(&self) -> ContentTransferEncoding {
        self.transfer_encoding
    }

    pub fn anomalies(&self) -> MimeAnomalies {
        self.anomalies
    }

    pub fn raw(&self) -> &'a [u8] {
        self.headers.data()
    }

    pub fn body(&self) -> &'a [u8] {
        self.headers.body()
    }

    pub fn preamble(&self) -> &'a [u8] {
        self.preamble
    }

    pub fn epilogue(&self) -> &'a [u8] {
        self.epilogue
    }

    pub fn children(&self) -> &[MimePart<'a>] {
        &self.children
    }

    pub fn is_multipart(&self) -> bool {
        self.content_type.is_multipart()
    }

    pub fn is_embedded_message(&self) -> bool {
        self.content_type.is_embedded_message() && self.children.len() == 1
    }

    pub fn disposition(&self) -> Option<ContentDisposition> {
        let header = self.headers.first(HeaderId::ContentDisposition)?;
        ContentDisposition::parse(&header.value_up_to(self.limits.max_header_value_bytes), &self.limits)
    }

    pub fn content_id(&self) -> Option<String> {
        let value = self.headers.first(HeaderId::ContentId)?.value_up_to(MAX_CONTENT_ID_BYTES);
        let value = value.trim();
        let id = value.strip_prefix('<').and_then(|rest| rest.strip_suffix('>')).map_or(value, str::trim);
        (!id.is_empty()).then(|| id.to_owned())
    }

    pub fn file_name(&self) -> Option<String> {
        self.file_name_given(self.disposition().as_ref())
    }

    pub(crate) fn file_name_given(&self, disposition: Option<&ContentDisposition>) -> Option<String> {
        disposition.and_then(ContentDisposition::file_name).or(self.content_type.name()).map(str::to_owned)
    }

    pub fn is_attachment(&self) -> bool {
        let disposition = self.disposition();
        match &disposition {
            Some(disposition) if disposition.is_attachment() => true,
            Some(disposition) if disposition.is_inline() => false,
            _ => {
                !self.is_multipart()
                    && !self.content_type.is_text()
                    && self.file_name_given(disposition.as_ref()).is_some()
            }
        }
    }

    pub fn iter(&self) -> Parts<'_, 'a> {
        Parts { stack: vec![self] }
    }

    pub fn decode_body_to(&self, output: &mut Vec<u8>, max_bytes: usize) -> DecodeResult {
        decode_to(self.body(), self.effective_encoding(), max_bytes.min(self.limits.max_decoded_bytes), output)
    }

    pub fn decoded_body(&self) -> Cow<'a, [u8]> {
        if self.effective_encoding().is_identity() && self.body().len() <= self.limits.max_decoded_bytes {
            return Cow::Borrowed(self.body());
        }

        let mut decoded = Vec::with_capacity(self.body().len());
        self.decode_body_to(&mut decoded, usize::MAX);
        Cow::Owned(decoded)
    }

    pub fn decoded_length(&self) -> usize {
        decoded_length(self.body(), self.effective_encoding(), self.limits.max_decoded_bytes)
    }

    pub fn text(&self, max_bytes: usize) -> DecodedText<'a> {
        let max_bytes = max_bytes.min(self.limits.max_decoded_bytes);
        let charset = self.content_type.charset();
        let mut anomalies = MimeAnomalies::NONE;
        let body = self.body();
        let mut truncated = false;
        let mut text = match self.effective_encoding() {
            encoding @ (ContentTransferEncoding::Base64 | ContentTransferEncoding::QuotedPrintable) => {
                let mut decoded = Vec::with_capacity(body.len().min(max_bytes));
                let result = decode_to(body, encoding, max_bytes, &mut decoded);
                truncated = result.truncated;
                anomalies |= result.anomalies;
                Cow::Owned(charsets::decode(&decoded, charset.as_deref(), &mut anomalies).into_owned())
            }
            encoding => {
                if encoding == ContentTransferEncoding::Unknown {
                    anomalies |= MimeAnomalies::UNKNOWN_TRANSFER_ENCODING;
                }

                truncated |= body.len() > max_bytes;
                let shown = if truncated { without_split_character(&body[..max_bytes]) } else { body };
                charsets::decode(shown, charset.as_deref(), &mut anomalies)
            }
        };
        if truncated {
            anomalies |= MimeAnomalies::DECODED_SIZE_LIMIT;
            if text.ends_with(char::REPLACEMENT_CHARACTER) {
                text.to_mut().pop();
            }
        }

        DecodedText { text, truncated, anomalies }
    }

    fn effective_encoding(&self) -> ContentTransferEncoding {
        let may_be_encoded = !self.is_multipart()
            && (!self.content_type.is_message()
                || (self.content_type.is_global_message() && !self.transfer_encoding.is_identity()));
        if may_be_encoded { self.transfer_encoding } else { ContentTransferEncoding::Binary }
    }
}

fn without_split_character(bytes: &[u8]) -> &[u8] {
    match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => &bytes[..error.valid_up_to()],
        _ => bytes,
    }
}

pub struct Parts<'p, 'a> {
    stack: Vec<&'p MimePart<'a>>,
}

impl<'p, 'a> Iterator for Parts<'p, 'a> {
    type Item = &'p MimePart<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let part = self.stack.pop()?;
        self.stack.extend(part.children.iter().rev());
        Some(part)
    }
}

#[derive(Debug, Clone)]
pub struct MimeMessage<'a> {
    root: MimePart<'a>,
    part_count: usize,
    anomalies: MimeAnomalies,
}

impl<'a> MimeMessage<'a> {
    pub fn parse(raw: &'a [u8]) -> Self {
        Self::parse_with(raw, &MimeLimits::default())
    }

    pub fn parse_with(raw: &'a [u8], limits: &MimeLimits) -> Self {
        let mut builder =
            TreeBuilder { limits, part_count: 0, anomalies: MimeAnomalies::NONE, open_boundaries: Vec::new() };
        let root = builder.part(raw, 0, 0, ContentType::text_plain());
        Self { root, part_count: builder.part_count, anomalies: builder.anomalies }
    }

    pub fn root(&self) -> &MimePart<'a> {
        &self.root
    }

    pub fn headers(&self) -> &HeaderList<'a> {
        &self.root.headers
    }

    pub fn raw(&self) -> &'a [u8] {
        self.root.raw()
    }

    pub fn limits(&self) -> &MimeLimits {
        &self.root.limits
    }

    pub fn part_count(&self) -> usize {
        self.part_count
    }

    pub fn anomalies(&self) -> MimeAnomalies {
        self.anomalies
    }

    pub fn parts(&self) -> Parts<'_, 'a> {
        self.root.iter()
    }
}

struct TreeBuilder<'l> {
    limits: &'l MimeLimits,
    part_count: usize,
    anomalies: MimeAnomalies,
    open_boundaries: Vec<String>,
}

impl TreeBuilder<'_> {
    fn part<'a>(&mut self, raw: &'a [u8], offset: usize, depth: usize, default_type: ContentType) -> MimePart<'a> {
        self.part_count += 1;
        let headers = HeaderList::parse_with(raw, self.limits);
        let content_type = match headers.first(HeaderId::ContentType) {
            Some(header) => {
                ContentType::parse_with(&header.value_up_to(self.limits.max_header_value_bytes), self.limits)
            }
            None => default_type,
        };
        let transfer_encoding = match headers.first(HeaderId::ContentTransferEncoding) {
            Some(header) => ContentTransferEncoding::parse(&header.value_up_to(MAX_TRANSFER_ENCODING_BYTES)),
            None => ContentTransferEncoding::SevenBit,
        };
        let mut anomalies = headers.anomalies() | content_type.anomalies();
        if transfer_encoding == ContentTransferEncoding::Unknown {
            anomalies |= MimeAnomalies::UNKNOWN_TRANSFER_ENCODING;
        }

        let mut part = MimePart {
            limits: *self.limits,
            depth,
            offset,
            headers,
            content_type,
            transfer_encoding,
            anomalies,
            preamble: &[],
            epilogue: &[],
            children: Vec::new(),
        };
        if part.is_multipart() {
            self.split_multipart(&mut part);
        } else if part.content_type.is_embedded_message() && transfer_encoding.is_identity() {
            self.open_embedded_message(&mut part);
        }

        self.anomalies |= part.anomalies;
        part
    }

    fn open_embedded_message(&mut self, part: &mut MimePart<'_>) {
        if part.depth >= self.limits.effective_max_depth() {
            part.anomalies |= MimeAnomalies::MAX_DEPTH_EXCEEDED;
        } else if self.part_count >= self.limits.max_parts {
            part.anomalies |= MimeAnomalies::TOO_MANY_PARTS;
        } else {
            let offset = part.offset + part.headers.body_offset();
            let inner = self.part(part.body(), offset, part.depth + 1, ContentType::text_plain());
            part.children.push(inner);
        }
    }

    fn split_multipart(&mut self, part: &mut MimePart<'_>) {
        if part.depth >= self.limits.effective_max_depth() {
            part.anomalies |= MimeAnomalies::MAX_DEPTH_EXCEEDED;
            return;
        }

        let usable = |boundary: &&str| {
            !boundary.is_empty()
                && boundary.chars().count() <= self.limits.max_boundary_length
                && !boundary.contains(['\r', '\n'])
        };
        let Some(boundary) = part.content_type.boundary().filter(usable).map(str::to_owned) else {
            part.anomalies |= MimeAnomalies::MISSING_BOUNDARY;
            return;
        };
        if self.open_boundaries.contains(&boundary) {
            part.anomalies |= MimeAnomalies::DUPLICATE_BOUNDARY;
            return;
        }

        let delimiter = format!("--{boundary}");
        self.open_boundaries.push(boundary);
        self.read_children(part, delimiter.as_bytes());
        self.open_boundaries.pop();
    }

    fn read_children(&mut self, part: &mut MimePart<'_>, delimiter: &[u8]) {
        let body = part.body();
        let body_offset = part.offset + part.headers.body_offset();
        let Some(mut current) = Delimiter::find(body, 0, delimiter) else {
            part.anomalies |= MimeAnomalies::MISSING_CLOSE_DELIMITER;
            part.preamble = body;
            return;
        };
        part.preamble = without_final_line_ending(&body[..current.start]);
        loop {
            if current.closes {
                part.epilogue = &body[current.next_line..];
                return;
            }

            if self.part_count >= self.limits.max_parts {
                part.anomalies |= MimeAnomalies::TOO_MANY_PARTS;
                return;
            }

            let start = current.next_line;
            let next = Delimiter::find(body, start, delimiter);
            let raw = match &next {
                Some(next) => without_final_line_ending(&body[start..next.start]),
                None => &body[start..],
            };
            let is_digest = part.content_type.subtype() == "digest";
            let default_type = if is_digest { ContentType::embedded_message() } else { ContentType::text_plain() };
            let child = self.part(raw, body_offset + start, part.depth + 1, default_type);
            part.children.push(child);
            match next {
                Some(next) => current = next,
                None => {
                    part.anomalies |= MimeAnomalies::MISSING_CLOSE_DELIMITER;
                    return;
                }
            }
        }
    }
}

fn without_final_line_ending(content: &[u8]) -> &[u8] {
    match content.strip_suffix(b"\n") {
        Some(rest) => rest.strip_suffix(b"\r").unwrap_or(rest),
        None => content,
    }
}

struct Delimiter {
    start: usize,
    next_line: usize,
    closes: bool,
}

impl Delimiter {
    fn find(body: &[u8], from: usize, delimiter: &[u8]) -> Option<Self> {
        let mut start = from;
        loop {
            if let Some(found) = Self::read(body, start, delimiter) {
                return Some(found);
            }

            start += memmem::find(body.get(start..)?, b"\n--")? + 1;
        }
    }

    fn read(body: &[u8], start: usize, delimiter: &[u8]) -> Option<Self> {
        let after = body.get(start..)?.strip_prefix(delimiter)?;
        let (rest, closes) = after.strip_prefix(b"--").map_or((after, false), |rest| (rest, true));
        let padding = rest.iter().take_while(|b| is_blank(**b)).count();
        let line_ending = match &rest[padding..] {
            [] => 0,
            [b'\n', ..] => 1,
            [b'\r', b'\n', ..] => 2,
            _ => return None,
        };
        let next_line = body.len() - rest.len() + padding + line_ending;
        Some(Self { start, next_line, closes })
    }
}
