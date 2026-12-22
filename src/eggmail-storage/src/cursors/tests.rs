use super::{decode, decode_position, encode, encode_position};

#[test]
fn a_position_is_read_back_and_garbage_is_refused() {
    let id = eggmail_core::ids::new_id();
    assert_eq!(decode_position(&encode_position(20_000, id)), Some((20_000, id)));
    assert_eq!(decode_position(&encode_position(-1, id)), Some((-1, id)));
    for garbage in ["", "###", &encode("no-colon"), &encode("12:not-an-id"), &encode(&format!("x:{id}"))] {
        assert_eq!(decode_position(garbage), None, "{garbage}");
    }
}

#[test]
fn a_cursor_carries_any_text_in_either_alphabet() {
    let text = "ü/+?>>>~~~";
    let cursor = encode(text);
    assert_eq!(decode(&cursor).as_deref(), Some(text));
    let standard = cursor.replace('-', "+").replace('_', "/");
    assert_eq!(decode(&format!("{standard}==")).as_deref(), Some(text));
}
