use std::borrow::Cow;

pub fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

pub fn utf8_or_latin1(input: &[u8]) -> Cow<'_, str> {
    match input.first() {
        Some(first) if first & 1 == 1 => Cow::Owned(latin1(input)),
        _ => String::from_utf8_lossy(input),
    }
}

pub(crate) fn has_control(text: &str) -> bool {
    text.contains(char::is_control)
}
