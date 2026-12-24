use eggmail_core::hex;

#[test]
fn bytes_are_written_in_lower_case_and_read_in_any_case() {
    assert_eq!(hex::encode(&[0, 0x0f, 0xa5, 0xff]), "000fa5ff");
    for text in ["000fa5ff", "000FA5FF"] {
        assert_eq!(hex::decode(text), Some([0, 0x0f, 0xa5, 0xff]), "{text}");
    }
}

#[test]
fn text_of_another_length_or_with_other_characters_is_refused() {
    for text in ["", "000fa5", "000fa5ff00", "000fa5f", "000fa5fg", "+00fa5ff", "00é0fa5"] {
        assert_eq!(hex::decode::<4>(text), None, "{text}");
    }
}
