use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use uuid::Uuid;

pub(crate) fn encode(value: &str) -> String {
    URL_SAFE_NO_PAD.encode(value)
}

pub(crate) fn decode(cursor: &str) -> Option<String> {
    if cursor.is_empty() {
        return None;
    }

    let standard = cursor.trim_end_matches('=').replace('+', "-").replace('/', "_");
    String::from_utf8(URL_SAFE_NO_PAD.decode(standard).ok()?).ok()
}

pub(crate) fn encode_position(number: i64, id: Uuid) -> String {
    encode(&format!("{number}:{id}"))
}

pub(crate) fn decode_position(cursor: &str) -> Option<(i64, Uuid)> {
    let decoded = decode(cursor)?;
    let (number, id) = decoded.split_once(':')?;
    Some((number.parse().ok()?, id.parse().ok()?))
}

#[cfg(test)]
mod tests;
