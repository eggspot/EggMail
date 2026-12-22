const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
const BITS_PER_CHARACTER: u32 = 5;

pub(crate) const fn encoded_length(byte_count: usize) -> usize {
    (byte_count * 8).div_ceil(BITS_PER_CHARACTER as usize)
}

pub(crate) fn character(value: usize) -> char {
    char::from(ALPHABET[value & 31])
}

pub(crate) fn value(character: u8) -> Option<u32> {
    match character.to_ascii_lowercase() {
        letter @ b'a'..=b'z' => Some(u32::from(letter - b'a')),
        digit @ b'2'..=b'7' => Some(u32::from(digit - b'2') + 26),
        _ => None,
    }
}

pub(crate) fn encode(data: &[u8]) -> String {
    let mut text = String::with_capacity(encoded_length(data.len()));
    let mut buffer: usize = 0;
    let mut bit_count = 0;
    for byte in data {
        buffer = ((buffer << 8) | usize::from(*byte)) & 0xFFFF;
        bit_count += 8;
        while bit_count >= BITS_PER_CHARACTER {
            bit_count -= BITS_PER_CHARACTER;
            text.push(character(buffer >> bit_count));
        }
    }

    if bit_count > 0 {
        text.push(character(buffer << (BITS_PER_CHARACTER - bit_count)));
    }

    text
}

pub(crate) fn decode<const LENGTH: usize>(text: &str) -> Option<[u8; LENGTH]> {
    if text.len() != encoded_length(LENGTH) {
        return None;
    }

    let mut output = [0; LENGTH];
    let mut remaining = output.iter_mut();
    let mut buffer: u32 = 0;
    let mut bit_count = 0;
    for character in text.bytes() {
        buffer = ((buffer << BITS_PER_CHARACTER) | value(character)?) & 0xFFFF;
        bit_count += BITS_PER_CHARACTER;
        if bit_count >= 8 {
            bit_count -= 8;
            *remaining.next()? = (buffer >> bit_count).to_le_bytes()[0];
        }
    }

    let unused_bits = buffer & ((1 << bit_count) - 1);
    (unused_bits == 0).then_some(output)
}
