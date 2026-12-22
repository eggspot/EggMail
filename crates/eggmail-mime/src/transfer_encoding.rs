use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use memchr::memchr;

use crate::anomalies::MimeAnomalies;
use crate::parameters::hex_value;

pub const MAX_ENCODED_LINE_LENGTH: usize = 76;
const BASE64_BYTES_PER_LINE: usize = 57;
const DECODE_CHUNK_SIZE: usize = 8192;
const MAX_PENDING_BLANKS: usize = 64;
const HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentTransferEncoding {
    SevenBit,
    EightBit,
    Binary,
    Base64,
    QuotedPrintable,
    Unknown,
}

impl ContentTransferEncoding {
    pub fn parse(value: &str) -> Self {
        const TOKENS: [(&str, ContentTransferEncoding); 7] = [
            ("", ContentTransferEncoding::SevenBit),
            ("7bit", ContentTransferEncoding::SevenBit),
            ("8bit", ContentTransferEncoding::EightBit),
            ("binary", ContentTransferEncoding::Binary),
            ("base64", ContentTransferEncoding::Base64),
            ("quoted-printable", ContentTransferEncoding::QuotedPrintable),
            ("x-quoted-printable", ContentTransferEncoding::QuotedPrintable),
        ];
        let token = value.split('(').next().unwrap_or_default().trim();
        TOKENS.iter().find(|(known, _)| known.eq_ignore_ascii_case(token)).map_or(Self::Unknown, |(_, value)| *value)
    }

    pub fn token(self) -> &'static str {
        match self {
            Self::SevenBit | Self::Unknown => "7bit",
            Self::EightBit => "8bit",
            Self::Binary => "binary",
            Self::Base64 => "base64",
            Self::QuotedPrintable => "quoted-printable",
        }
    }

    pub fn is_identity(self) -> bool {
        matches!(self, Self::SevenBit | Self::EightBit | Self::Binary)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecodeResult {
    pub bytes_written: usize,
    pub truncated: bool,
    pub anomalies: MimeAnomalies,
}

#[derive(Debug, Default)]
pub struct Base64Decoder {
    accumulator: u32,
    count: u8,
    anomalies: MimeAnomalies,
}

enum Base64Symbol {
    Value(u8),
    Blank,
    Padding,
    Invalid,
}

static BASE64_SYMBOLS: [Base64Symbol; 256] = {
    let mut table = [const { Base64Symbol::Invalid }; 256];
    let mut i = 0u8;
    while i < 26 {
        table[(b'A' + i) as usize] = Base64Symbol::Value(i);
        table[(b'a' + i) as usize] = Base64Symbol::Value(26 + i);
        if i < 10 {
            table[(b'0' + i) as usize] = Base64Symbol::Value(52 + i);
        }
        i += 1;
    }
    table[b'+' as usize] = Base64Symbol::Value(62);
    table[b'-' as usize] = Base64Symbol::Value(62);
    table[b'/' as usize] = Base64Symbol::Value(63);
    table[b'_' as usize] = Base64Symbol::Value(63);
    table[b' ' as usize] = Base64Symbol::Blank;
    table[b'\t' as usize] = Base64Symbol::Blank;
    table[b'\r' as usize] = Base64Symbol::Blank;
    table[b'\n' as usize] = Base64Symbol::Blank;
    table[b'=' as usize] = Base64Symbol::Padding;
    table
};

impl Base64Decoder {
    pub fn anomalies(&self) -> MimeAnomalies {
        self.anomalies
    }

    pub fn decode(&mut self, source: &[u8], output: &mut Vec<u8>) {
        for byte in source {
            match BASE64_SYMBOLS[usize::from(*byte)] {
                Base64Symbol::Value(value) => {
                    self.accumulator = (self.accumulator << 6) | u32::from(value);
                    self.count += 1;
                    if self.count == 4 {
                        output.extend_from_slice(&self.accumulator.to_be_bytes()[1..]);
                        self.reset();
                    }
                }
                Base64Symbol::Blank => {}
                Base64Symbol::Padding => {
                    if self.count == 1 {
                        self.anomalies |= MimeAnomalies::MALFORMED_BASE64;
                    }

                    self.flush_partial_quantum(output);
                }
                Base64Symbol::Invalid => self.anomalies |= MimeAnomalies::MALFORMED_BASE64,
            }
        }
    }

    pub fn finish(&mut self, output: &mut Vec<u8>) {
        if self.count > 0 {
            self.anomalies |= MimeAnomalies::MALFORMED_BASE64;
        }

        self.flush_partial_quantum(output);
    }

    fn flush_partial_quantum(&mut self, output: &mut Vec<u8>) {
        match self.count {
            2 => output.push((self.accumulator >> 4) as u8),
            3 => output.extend_from_slice(&[(self.accumulator >> 10) as u8, (self.accumulator >> 2) as u8]),
            _ => {}
        }

        self.reset();
    }

    fn reset(&mut self) {
        self.accumulator = 0;
        self.count = 0;
    }
}

#[derive(Debug, Default, Clone, Copy)]
enum QuotedPrintableState {
    #[default]
    Text,
    Escape,
    EscapeWithHighDigit(u8),
    EscapeWithCarriageReturn,
}

#[derive(Debug, Default)]
pub struct QuotedPrintableDecoder {
    state: QuotedPrintableState,
    pending_blanks: Vec<u8>,
    anomalies: MimeAnomalies,
}

impl QuotedPrintableDecoder {
    pub fn anomalies(&self) -> MimeAnomalies {
        self.anomalies
    }

    pub fn decode(&mut self, source: &[u8], output: &mut Vec<u8>) {
        for &byte in source {
            match self.state {
                QuotedPrintableState::Text => self.text(byte, output),
                QuotedPrintableState::Escape => match byte {
                    b'\r' => self.state = QuotedPrintableState::EscapeWithCarriageReturn,
                    b'\n' => self.state = QuotedPrintableState::Text,
                    _ if hex_value(byte).is_some() => self.state = QuotedPrintableState::EscapeWithHighDigit(byte),
                    _ => {
                        output.push(b'=');
                        self.malformed();
                        self.text(byte, output);
                    }
                },
                QuotedPrintableState::EscapeWithHighDigit(high) => match (hex_value(high), hex_value(byte)) {
                    (Some(high), Some(low)) => {
                        output.push((high << 4) | low);
                        self.state = QuotedPrintableState::Text;
                    }
                    _ => {
                        output.extend_from_slice(&[b'=', high]);
                        self.malformed();
                        self.text(byte, output);
                    }
                },
                QuotedPrintableState::EscapeWithCarriageReturn => {
                    if byte == b'\n' {
                        self.state = QuotedPrintableState::Text;
                    } else {
                        self.malformed();
                        self.text(byte, output);
                    }
                }
            }
        }
    }

    pub fn finish(&mut self, output: &mut Vec<u8>) {
        match self.state {
            QuotedPrintableState::Escape => {
                output.push(b'=');
                self.malformed();
            }
            QuotedPrintableState::EscapeWithHighDigit(high) => {
                output.extend_from_slice(&[b'=', high]);
                self.malformed();
            }
            QuotedPrintableState::Text | QuotedPrintableState::EscapeWithCarriageReturn => {}
        }

        self.state = QuotedPrintableState::Text;
        self.pending_blanks.clear();
    }

    fn malformed(&mut self) {
        self.anomalies |= MimeAnomalies::MALFORMED_QUOTED_PRINTABLE;
        self.state = QuotedPrintableState::Text;
    }

    fn text(&mut self, byte: u8, output: &mut Vec<u8>) {
        match byte {
            b' ' | b'\t' => {
                if self.pending_blanks.len() == MAX_PENDING_BLANKS {
                    output.append(&mut self.pending_blanks);
                }

                self.pending_blanks.push(byte);
            }
            b'\r' | b'\n' => {
                self.pending_blanks.clear();
                output.push(byte);
            }
            _ => {
                output.append(&mut self.pending_blanks);
                if byte == b'=' {
                    self.state = QuotedPrintableState::Escape;
                } else {
                    output.push(byte);
                }
            }
        }
    }
}

enum BodyDecoder {
    Base64(Base64Decoder),
    QuotedPrintable(QuotedPrintableDecoder),
    Identity,
}

impl BodyDecoder {
    fn new(encoding: ContentTransferEncoding) -> Self {
        match encoding {
            ContentTransferEncoding::Base64 => Self::Base64(Base64Decoder::default()),
            ContentTransferEncoding::QuotedPrintable => Self::QuotedPrintable(QuotedPrintableDecoder::default()),
            _ => Self::Identity,
        }
    }

    fn decode(&mut self, chunk: &[u8], output: &mut Vec<u8>) {
        match self {
            Self::Base64(decoder) => decoder.decode(chunk, output),
            Self::QuotedPrintable(decoder) => decoder.decode(chunk, output),
            Self::Identity => output.extend_from_slice(chunk),
        }
    }

    fn finish(&mut self, output: &mut Vec<u8>) {
        match self {
            Self::Base64(decoder) => decoder.finish(output),
            Self::QuotedPrintable(decoder) => decoder.finish(output),
            Self::Identity => {}
        }
    }

    fn anomalies(&self) -> MimeAnomalies {
        match self {
            Self::Base64(decoder) => decoder.anomalies(),
            Self::QuotedPrintable(decoder) => decoder.anomalies(),
            Self::Identity => MimeAnomalies::NONE,
        }
    }
}

pub fn decode_in_chunks(
    body: &[u8],
    encoding: ContentTransferEncoding,
    max_bytes: usize,
    mut sink: impl FnMut(&[u8]),
) -> DecodeResult {
    let mut decoder = BodyDecoder::new(encoding);
    let mut buffer = Vec::with_capacity(DECODE_CHUNK_SIZE.min(body.len()) + MAX_PENDING_BLANKS);
    let mut result = DecodeResult::default();
    let mut deliver = |buffer: &mut Vec<u8>, result: &mut DecodeResult| {
        let room = max_bytes - result.bytes_written;
        result.truncated = buffer.len() > room;
        let fitting = &buffer[..buffer.len().min(room)];
        result.bytes_written += fitting.len();
        sink(fitting);
        buffer.clear();
    };
    for chunk in body.chunks(DECODE_CHUNK_SIZE) {
        decoder.decode(chunk, &mut buffer);
        deliver(&mut buffer, &mut result);
        if result.truncated {
            break;
        }
    }

    if !result.truncated {
        decoder.finish(&mut buffer);
        deliver(&mut buffer, &mut result);
    }

    result.anomalies = decoder.anomalies();
    if encoding == ContentTransferEncoding::Unknown {
        result.anomalies |= MimeAnomalies::UNKNOWN_TRANSFER_ENCODING;
    }

    if result.truncated {
        result.anomalies |= MimeAnomalies::DECODED_SIZE_LIMIT;
    }

    result
}

pub fn decode_to(
    body: &[u8],
    encoding: ContentTransferEncoding,
    max_bytes: usize,
    output: &mut Vec<u8>,
) -> DecodeResult {
    decode_in_chunks(body, encoding, max_bytes, |bytes| output.extend_from_slice(bytes))
}

pub fn decoded_length(body: &[u8], encoding: ContentTransferEncoding, max_bytes: usize) -> usize {
    match encoding {
        ContentTransferEncoding::Base64 | ContentTransferEncoding::QuotedPrintable => {
            decode_in_chunks(body, encoding, max_bytes, |_| {}).bytes_written
        }
        _ => body.len().min(max_bytes),
    }
}

pub fn append_base64(output: &mut Vec<u8>, data: &[u8]) {
    output.reserve(data.len() / BASE64_BYTES_PER_LINE * (MAX_ENCODED_LINE_LENGTH + 2) + MAX_ENCODED_LINE_LENGTH + 2);
    let mut line = String::with_capacity(MAX_ENCODED_LINE_LENGTH);
    for (index, chunk) in data.chunks(BASE64_BYTES_PER_LINE).enumerate() {
        if index > 0 {
            output.extend_from_slice(b"\r\n");
        }

        line.clear();
        STANDARD.encode_string(chunk, &mut line);
        output.extend_from_slice(line.as_bytes());
    }
}

pub fn append_quoted_printable(output: &mut Vec<u8>, data: &[u8]) {
    output.reserve(data.len() + data.len() / 8);
    let mut rest = data;
    while !rest.is_empty() {
        let line_feed = memchr(b'\n', rest);
        let line = &rest[..line_feed.unwrap_or(rest.len())];
        let content = if line_feed.is_some() { line.strip_suffix(b"\r").unwrap_or(line) } else { line };
        append_quoted_printable_line(output, content);
        rest = match line_feed {
            Some(at) => {
                output.extend_from_slice(b"\r\n");
                &rest[at + 1..]
            }
            None => &[],
        };
    }
}

fn append_quoted_printable_line(output: &mut Vec<u8>, content: &[u8]) {
    let mut column = 0;
    for (index, &byte) in content.iter().enumerate() {
        let is_last = index + 1 == content.len();
        let mut literal = matches!(byte, 33..=126 if byte != b'=') || (matches!(byte, b' ' | b'\t') && !is_last);
        let width = if literal { 1 } else { 3 };
        let room = if is_last { MAX_ENCODED_LINE_LENGTH } else { MAX_ENCODED_LINE_LENGTH - 1 };
        if column + width > room {
            output.extend_from_slice(b"=\r\n");
            column = 0;
            let could_forge_a_delimiter = byte == b'-';
            literal &= !could_forge_a_delimiter;
        }

        if literal {
            output.push(byte);
            column += 1;
        } else {
            let escape = [b'=', HEX_DIGITS[usize::from(byte >> 4)], HEX_DIGITS[usize::from(byte & 0xF)]];
            output.extend_from_slice(&escape);
            column += 3;
        }
    }
}

pub fn choose_for_text(text: &[u8], allow_eight_bit: bool, max_line_length: usize) -> ContentTransferEncoding {
    let has_controls = text.iter().any(|b| b.is_ascii_control() && !matches!(b, b'\t' | b'\r' | b'\n'));
    if has_controls {
        return ContentTransferEncoding::Base64;
    }

    let longest_line = text.split(|b| *b == b'\n').map(<[u8]>::len).max().unwrap_or(0);
    let lines_fit = longest_line <= max_line_length;
    let non_ascii = text.iter().filter(|b| !b.is_ascii()).count();
    match non_ascii {
        0 if lines_fit => ContentTransferEncoding::SevenBit,
        0 => ContentTransferEncoding::QuotedPrintable,
        _ if allow_eight_bit && lines_fit => ContentTransferEncoding::EightBit,
        _ if non_ascii * 3 > text.len() => ContentTransferEncoding::Base64,
        _ => ContentTransferEncoding::QuotedPrintable,
    }
}
