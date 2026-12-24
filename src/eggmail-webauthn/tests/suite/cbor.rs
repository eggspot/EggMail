use eggmail_webauthn::Cbor;

#[test]
fn the_examples_of_rfc_8949_are_read() {
    let cases: [(&[u8], Cbor<'_>); 8] = [
        (&[0x00], Cbor::Int(0)),
        (&[0x18, 0x64], Cbor::Int(100)),
        (&[0x39, 0x03, 0xe7], Cbor::Int(-1000)),
        (&[0x44, 1, 2, 3, 4], Cbor::Bytes(&[1, 2, 3, 4])),
        (&[0x64, 0x49, 0x45, 0x54, 0x46], Cbor::Text("IETF")),
        (&[0x83, 1, 2, 3], Cbor::List(vec![Cbor::Int(1), Cbor::Int(2), Cbor::Int(3)])),
        (&[0xa1, 0x01, 0x02], Cbor::Map(vec![(Cbor::Int(1), Cbor::Int(2))])),
        (&[0xf5], Cbor::Flag(true)),
    ];
    for (bytes, expected) in cases {
        assert_eq!(Cbor::parse(bytes), Some((expected, [].as_slice())), "{bytes:x?}");
    }
}

#[test]
fn cut_and_hostile_input_is_refused() {
    let deep = [0x81; 64];
    let huge_list = [0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
    for bytes in [&[][..], &[0x44, 1], &[0x5f], &[0xa1, 1], &[0x61, 0xff], &deep, &huge_list] {
        assert_eq!(Cbor::parse(bytes), None, "{bytes:x?}");
    }
}
