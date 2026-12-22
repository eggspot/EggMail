use std::borrow::Cow;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::anomalies::MimeAnomalies;
use crate::charsets;
use crate::parameters::hex_value;
use crate::transfer_encoding::Base64Decoder;

const MAX_ENCODED_WORD_LENGTH: usize = 75;
const MAX_CHARSET_LENGTH: usize = 64;
const MAX_PLAIN_WORD_LENGTH: usize = 900;
const START: &str = "=?";
const Q_PREFIX: &str = "=?utf-8?Q?";
const B_PREFIX: &str = "=?utf-8?B?";
const END: &str = "?=";
const PAYLOAD_CAPACITY: usize = MAX_ENCODED_WORD_LENGTH - Q_PREFIX.len() - END.len();

pub fn decode(text: &str) -> Cow<'_, str> {
    decode_noting(text, &mut MimeAnomalies::default())
}

pub fn decode_noting<'a>(text: &'a str, anomalies: &mut MimeAnomalies) -> Cow<'a, str> {
    if !text.contains(START) {
        return Cow::Borrowed(text);
    }

    let mut output = String::with_capacity(text.len());
    let mut run = Run::default();
    let mut blanks_after_word = "";
    let mut rest = text;
    while let Some(at) = rest.find(START) {
        let literal = &rest[..at];
        if !literal.is_empty() {
            if run.is_active() && literal.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n')) {
                blanks_after_word = literal;
            } else {
                run.flush(&mut output, anomalies);
                output.push_str(literal);
            }
        }

        let candidate = &rest[at..];
        match EncodedWord::read(candidate).and_then(|word| word.payload_bytes().map(|bytes| (word, bytes))) {
            Some((word, bytes)) => {
                run.append(word.charset, &bytes, &mut output, anomalies);
                rest = &candidate[word.length..];
            }
            None => {
                run.flush(&mut output, anomalies);
                output.push_str(blanks_after_word);
                output.push_str(START);
                *anomalies |= MimeAnomalies::INVALID_ENCODED_WORD;
                rest = &candidate[START.len()..];
            }
        }

        blanks_after_word = "";
    }

    run.flush(&mut output, anomalies);
    output.push_str(rest);
    Cow::Owned(output)
}

pub fn decode_word(word: &str) -> Option<String> {
    EncodedWord::read(word).filter(|parsed| parsed.length == word.len())?;
    let mut anomalies = MimeAnomalies::NONE;
    let text = decode_noting(word, &mut anomalies).into_owned();
    (!anomalies.has_any(MimeAnomalies::INVALID_ENCODED_WORD)).then_some(text)
}

struct EncodedWord<'a> {
    length: usize,
    charset: &'a str,
    is_base64: bool,
    payload: &'a str,
}

impl<'a> EncodedWord<'a> {
    fn read(text: &'a str) -> Option<Self> {
        let after_start = text.strip_prefix(START)?;
        let is_charset_byte =
            |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'+' | b'*');
        let charset_length = after_start.bytes().take_while(is_charset_byte).count();
        if charset_length == 0 || charset_length > MAX_CHARSET_LENGTH {
            return None;
        }

        let charset = after_start[..charset_length].split('*').next().filter(|charset| !charset.is_empty())?;
        let is_base64 = match after_start.as_bytes()[charset_length..] {
            [b'?', b'B' | b'b', b'?', ..] => true,
            [b'?', b'Q' | b'q', b'?', ..] => false,
            _ => return None,
        };
        let after_encoding = &after_start[charset_length + 3..];
        let payload_length = after_encoding.bytes().take_while(|b| matches!(b, b'!'..=b'~') && *b != b'?').count();
        if !after_encoding[payload_length..].starts_with(END) {
            return None;
        }

        Some(Self {
            length: START.len() + charset_length + 3 + payload_length + END.len(),
            charset,
            is_base64,
            payload: &after_encoding[..payload_length],
        })
    }

    fn payload_bytes(&self) -> Option<Vec<u8>> {
        let payload = self.payload.as_bytes();
        let mut bytes = Vec::with_capacity(payload.len());
        if !self.is_base64 {
            decode_q(payload, &mut bytes);
            return Some(bytes);
        }

        let mut decoder = Base64Decoder::default();
        decoder.decode(payload, &mut bytes);
        decoder.finish(&mut bytes);
        let only_padding_may_be_wrong =
            payload.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='));
        (decoder.anomalies().is_empty() || only_padding_may_be_wrong).then_some(bytes)
    }
}

fn decode_q(payload: &[u8], output: &mut Vec<u8>) {
    let mut i = 0;
    while i < payload.len() {
        let escaped = match payload[i..] {
            [b'=', high, low, ..] => hex_value(high).zip(hex_value(low)),
            _ => None,
        };
        match (escaped, payload[i]) {
            (Some((high, low)), _) => {
                output.push((high << 4) | low);
                i += 3;
                continue;
            }
            (None, b'_') => output.push(b' '),
            (None, byte) => output.push(byte),
        }

        i += 1;
    }
}

#[derive(Default)]
struct Run {
    charset: Option<String>,
    bytes: Vec<u8>,
}

impl Run {
    fn is_active(&self) -> bool {
        self.charset.is_some()
    }

    fn append(&mut self, charset: &str, bytes: &[u8], output: &mut String, anomalies: &mut MimeAnomalies) {
        if self.charset.as_deref().is_some_and(|current| !current.eq_ignore_ascii_case(charset)) {
            self.flush(output, anomalies);
        }

        self.charset.get_or_insert_with(|| charset.to_ascii_lowercase());
        self.bytes.extend_from_slice(bytes);
    }

    fn flush(&mut self, output: &mut String, anomalies: &mut MimeAnomalies) {
        if let Some(charset) = self.charset.take() {
            output.push_str(&charsets::decode(&self.bytes, Some(&charset), anomalies));
            self.bytes.clear();
        }
    }
}

pub fn requires_encoding(text: &str) -> bool {
    text.bytes().any(|b| !matches!(b, b'\t' | b' '..=b'~')) || text.contains(START)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongWords {
    Encode,
    Keep,
}

pub fn encode(value: &str, long_words: LongWords) -> Cow<'_, str> {
    let must_encode = |word: &str| {
        requires_encoding(word) || (long_words == LongWords::Encode && word.len() > MAX_PLAIN_WORD_LENGTH)
    };
    let mut group: Option<(usize, usize)> = None;
    let mut start = 0;
    for word in value.split([' ', '\t']) {
        let end = start + word.len();
        if must_encode(word) {
            group = Some((group.map_or(start, |(first, _)| first), end));
        }

        start = end + 1;
    }

    let Some((first, last)) = group else {
        return Cow::Borrowed(value);
    };
    let mut output = String::with_capacity(value.len() * 2);
    output.push_str(&value[..first]);
    append_words(&mut output, &value[first..last]);
    output.push_str(&value[last..]);
    Cow::Owned(output)
}

pub fn encode_words(text: &str) -> String {
    let mut output = String::with_capacity(text.len() * 2);
    append_words(&mut output, text);
    output
}

fn is_q_literal(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'!' | b'*' | b'+' | b'-' | b'/')
}

fn q_width(byte: u8) -> usize {
    if is_q_literal(byte) || byte == b' ' { 1 } else { 3 }
}

fn append_words(output: &mut String, text: &str) {
    let q_length: usize = text.bytes().map(q_width).sum();
    let base64_length = text.len().div_ceil(3) * 4;
    let use_q = q_length < base64_length;
    let mut rest = text;
    while !rest.is_empty() {
        let (word, remaining) = rest.split_at(fitting_length(rest, use_q));
        if use_q {
            output.push_str(Q_PREFIX);
            append_q(output, word);
        } else {
            output.push_str(B_PREFIX);
            STANDARD.encode_string(word, output);
        }

        output.push_str(END);
        rest = remaining;
        if !rest.is_empty() {
            output.push(' ');
        }
    }
}

fn fitting_length(text: &str, use_q: bool) -> usize {
    let mut q_total = 0;
    let mut fitting = 0;
    for (start, c) in text.char_indices() {
        let end = start + c.len_utf8();
        let encoded_length = if use_q {
            q_total += text.as_bytes()[start..end].iter().map(|b| q_width(*b)).sum::<usize>();
            q_total
        } else {
            end.div_ceil(3) * 4
        };
        if encoded_length > PAYLOAD_CAPACITY && fitting > 0 {
            break;
        }

        fitting = end;
    }

    fitting
}

fn append_q(output: &mut String, word: &str) {
    const HEX_DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    for byte in word.bytes() {
        if byte == b' ' {
            output.push('_');
        } else if is_q_literal(byte) {
            output.push(char::from(byte));
        } else {
            output.push('=');
            output.push(char::from(HEX_DIGITS[usize::from(byte >> 4)]));
            output.push(char::from(HEX_DIGITS[usize::from(byte & 0xF)]));
        }
    }
}
