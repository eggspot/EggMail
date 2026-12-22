use eggmail_dsn::forward_hops::{HEADER_NAME, MAX_HOPS};
use eggmail_dsn::{ForwardHopMarker, KeyRing};

use crate::support::{fresh_ring, ring};

const MESSAGE: &[u8] = b"From: a@sender.test\r\nSubject: s\r\n\r\nbody\r\n";

fn with_field(field: &str) -> Vec<u8> {
    [field.as_bytes(), b"\r\n", MESSAGE].concat()
}

#[test]
fn a_marker_is_valid_for_its_own_body_and_count_only() {
    let marker = ForwardHopMarker::new(fresh_ring());
    let body_hash = ForwardHopMarker::body_hash(b"body\r\n");
    let value = marker.value(2, &body_hash);
    let signature = value.strip_prefix("2; ").expect("the count comes first");
    assert!(signature.len() == 16 && signature.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
    assert_eq!(marker.verify(&value, &body_hash), Some(2));
    assert_eq!(marker.verify(&format!("  {value} "), &body_hash), Some(2));
    assert_eq!(marker.verify(&value.to_ascii_uppercase(), &body_hash), Some(2));
    assert_eq!(marker.verify(&value, &ForwardHopMarker::body_hash(b"other\r\n")), None);
    assert_eq!(marker.verify(&format!("1; {signature}"), &body_hash), None);
}

#[test]
fn a_malformed_or_forged_marker_never_verifies() {
    let marker = ForwardHopMarker::new(fresh_ring());
    let body_hash = ForwardHopMarker::body_hash(b"body");
    for value in [
        "",
        "3",
        "3;",
        "; 0123456789abcdef",
        "x; 0123456789abcdef",
        "-1; 0123456789abcdef",
        "+1; 0123456789abcdef",
        "99999; 0123456789abcdef",
        "3; 0123456789abcde",
        "3; 0123456789abcdef0",
        "3; +123456789abcdef",
        "3; 0123456789abcdeg",
        "3; 0123456789abcdef",
    ] {
        assert_eq!(marker.verify(value, &body_hash), None, "{value:?}");
    }
}

#[test]
fn the_count_has_one_to_three_digits_and_is_at_least_one() {
    let marker = ForwardHopMarker::new(fresh_ring());
    let body_hash = ForwardHopMarker::body_hash(b"x");
    for (hops, expected) in [(0, None), (1, Some(1)), (999, Some(999)), (1000, None)] {
        assert_eq!(marker.verify(&marker.value(hops, &body_hash), &body_hash), expected);
    }

    assert_eq!(MAX_HOPS, 3);
}

#[test]
fn every_key_of_the_ring_verifies_and_the_active_one_signs() {
    let old_key = KeyRing::generate_key();
    let body_hash = ForwardHopMarker::body_hash(b"body");
    let from_old_key = ForwardHopMarker::new(ring(&[(1, old_key.clone())], 1)).value(1, &body_hash);
    let rotated = ForwardHopMarker::new(ring(&[(1, old_key), (2, KeyRing::generate_key())], 2));
    assert_eq!(rotated.verify(&from_old_key, &body_hash), Some(1));
    assert_ne!(rotated.value(1, &body_hash), from_old_key);
    assert_eq!(ForwardHopMarker::new(fresh_ring()).verify(&from_old_key, &body_hash), None);
}

#[test]
fn a_forward_replaces_the_marker_of_the_one_before() {
    let marker = ForwardHopMarker::new(fresh_ring());
    let once = marker.apply(MESSAGE, 1).expect("a marked message");
    let twice = marker.apply(&once, 2).expect("a marked message");
    assert_eq!(marker.read_valid_hops(MESSAGE), 0);
    assert_eq!(marker.read_valid_hops(&once), 1);
    assert_eq!(marker.read_valid_hops(&twice), 2);
    let text = String::from_utf8(twice).expect("an ASCII message");
    assert_eq!(text.matches(HEADER_NAME).count(), 1);
    assert!(text.starts_with(HEADER_NAME));
    assert!(text.ends_with("Subject: s\r\n\r\nbody\r\n"));
}

#[test]
fn the_highest_valid_marker_of_a_message_counts() {
    let marker = ForwardHopMarker::new(fresh_ring());
    let body_hash = ForwardHopMarker::body_hash(b"body\r\n");
    let valid = |hops| marker.value(hops, &body_hash);
    for (fields, expected) in [
        (format!("{HEADER_NAME}: {}\r\n{HEADER_NAME}: {}", valid(1), valid(3)), 3),
        (format!("{HEADER_NAME}: {}\r\n{HEADER_NAME}: 9; 0123456789abcdef", valid(2)), 2),
        (format!("x-eggmail-hops : {}", valid(2)), 2),
        (format!("{HEADER_NAME}: 9; 0123456789abcdef"), 0),
        (format!("{HEADER_NAME}-Other: {}", valid(2)), 0),
    ] {
        assert_eq!(marker.read_valid_hops(&with_field(&fields)), expected, "{fields:?}");
    }
}
