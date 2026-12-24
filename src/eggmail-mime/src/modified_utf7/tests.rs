use super::{decode, encode};

#[test]
fn names_travel_in_modified_utf7() {
    let cases = [
        ("Sent", "Sent"),
        ("Tom & Jerry", "Tom &- Jerry"),
        ("~peter/mail/台北/日本語", "~peter/mail/&U,BTFw-/&ZeVnLIqe-"),
        ("Đã gửi", "&ARAA4w- g&Hu0-i"),
        ("😀", "&2D3eAA-"),
        ("a\tb", "a&AAk-b"),
        ("", ""),
    ];
    for (name, encoded) in cases {
        assert_eq!(encode(name), encoded);
        assert_eq!(decode(encoded).as_deref(), Some(name));
    }
}

#[test]
fn broken_names_are_refused() {
    for name in ["&", "a&b", "&U,B-", "&2D0-", "&!!!-", "&AA-"] {
        assert_eq!(decode(name), None, "{name}");
    }
}
