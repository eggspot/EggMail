use std::fmt::Write as _;

pub(crate) fn append_field(text: &mut String, name: &str, value: &str) {
    let _ = write!(text, "{name}: {value}\r\n");
}

pub(crate) fn typed_address(address: &str) -> String {
    let address = printable(address);
    let address_type = if address.is_ascii() { "rfc822" } else { "utf-8" };
    format!("{address_type}; {address}")
}

pub(crate) fn printable(text: &str) -> String {
    let printable: String = text.chars().map(|c| if c.is_control() || is_bidi_control(c) { ' ' } else { c }).collect();
    printable.trim().to_owned()
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}
