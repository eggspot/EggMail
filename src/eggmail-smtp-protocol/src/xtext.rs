use std::fmt::Write;

pub fn encode(value: &str) -> String {
    value.bytes().fold(String::with_capacity(value.len()), |mut text, byte| {
        if is_plain(byte) {
            text.push(char::from(byte));
        } else {
            let _ = write!(text, "+{byte:02X}");
        }

        text
    })
}

pub fn decode(text: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((first, following)) = rest.split_first() {
        if *first == b'+' {
            let (digits, following) = following.split_first_chunk::<2>()?;
            decoded.push((hex_value(digits[0])? << 4) | hex_value(digits[1])?);
            rest = following;
        } else if is_plain(*first) {
            decoded.push(*first);
            rest = following;
        } else {
            return None;
        }
    }

    String::from_utf8(decoded).ok()
}

fn is_plain(byte: u8) -> bool {
    byte.is_ascii_graphic() && !matches!(byte, b'+' | b'=')
}

fn hex_value(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).and_then(|value| u8::try_from(value).ok())
}
