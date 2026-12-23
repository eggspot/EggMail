use eggmail_dsn::sender_rewriting::{DEFAULT_MAX_AGE_DAYS, MAX_LOCAL_PART_LENGTH, is_rewritten};
use eggmail_dsn::{InvalidMaxAge, KeyRing, SenderRewriter};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

use crate::support::{fresh_ring, ring};

const NOON: OffsetDateTime = datetime!(2026-10-16 12:00 UTC);

fn fresh_rewriter() -> SenderRewriter {
    SenderRewriter::new(fresh_ring(), DEFAULT_MAX_AGE_DAYS).expect("a valid age")
}

fn is_base32(text: &str, length: usize) -> bool {
    text.len() == length && text.bytes().all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7'))
}

fn shortened_digest(local_part: &str) -> &str {
    let fields: Vec<&str> = local_part.split('=').collect();
    let &["SRS0", hash, day, "x", digest] = fields.as_slice() else {
        panic!("{local_part:?} is not in the short form");
    };
    assert!(is_base32(hash, 8) && is_base32(day, 2), "{local_part:?}");
    assert!(digest.len() == 32 && digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), "{digest:?}");
    digest
}

#[test]
fn a_rewritten_address_carries_a_hash_the_day_and_the_original_address() {
    let rewriter = fresh_rewriter();
    let local_part = rewriter.local_part("Sender.Test", "Bob.Smith+tag", NOON);
    let fields: Vec<&str> = local_part.split('=').collect();
    assert_eq!((fields.len(), fields[0]), (5, "SRS0"));
    assert!(is_base32(fields[1], 8) && is_base32(fields[2], 2), "{local_part:?}");
    assert_eq!(fields[3..], ["sender.test", "bob.smith+tag"]);
    assert!(rewriter.verify(&local_part, NOON));
    assert_eq!(
        rewriter.address("sender.test", "Bob.Smith+tag", "forward.example", NOON),
        format!("{local_part}@forward.example")
    );
}

#[test]
fn an_address_with_any_changed_part_is_not_ours() {
    let rewriter = fresh_rewriter();
    let valid = rewriter.local_part("sender.test", "bob", NOON);
    let changed_at = |position: usize| {
        let other = if &valid[position..=position] == "a" { "b" } else { "a" };
        format!("{}{other}{}", &valid[..position], &valid[position + 1..])
    };
    for forged in [
        valid.replace("sender.test", "sender.tesu"),
        valid.replace("=bob", "=rob"),
        valid.replace("=sender.test=bob", "=sender.testb=ob"),
        changed_at(5),
        changed_at(14),
        format!("{valid}x"),
        valid[..valid.len() - 1].to_owned(),
        format!("SRS1={}", &valid[5..]),
        "SRS0=".to_owned(),
        "SRS0=abcdefgh=ab=x".to_owned(),
        "SRS0=abcdefgh=ab==bob".to_owned(),
        "SRS0=abcdefgh=ab=sender.test=".to_owned(),
        format!("SRS0=abcdefgh=ab={}=bob", "\u{e4}".repeat(20)),
        format!("SRS0=abcdefgh=ab=sender.test={}", "a".repeat(45)),
        "bob".to_owned(),
        String::new(),
    ] {
        assert!(!rewriter.verify(&forged, NOON), "{forged:?}");
    }

    assert!(rewriter.verify(&valid.to_ascii_uppercase(), NOON));
}

#[test]
fn an_address_is_valid_for_the_configured_number_of_days() {
    let rewriter = fresh_rewriter();
    let local_part = rewriter.local_part("sender.test", "bob", NOON);
    let is_valid = |after: Duration| rewriter.verify(&local_part, NOON + after);
    assert!(is_valid(Duration::days(20) + Duration::hours(11)));
    for after in [Duration::days(21), Duration::days(200), Duration::days(-1), Duration::days(-5)] {
        assert!(!is_valid(after), "after {after}");
    }
}

#[test]
fn the_age_is_right_across_the_wrap_of_the_day_counter() {
    let rewriter = fresh_rewriter();
    for days in 0..1024 {
        let made = NOON + Duration::days(days);
        let local_part = rewriter.local_part("sender.test", "bob", made);
        assert!(rewriter.verify(&local_part, made + Duration::days(10)), "made after {days} days");
        assert!(!rewriter.verify(&local_part, made + Duration::days(30)), "made after {days} days");
    }
}

#[test]
fn a_caller_can_ask_for_another_age() {
    let rewriter = SenderRewriter::new(fresh_ring(), 2).expect("a valid age");
    let local_part = rewriter.local_part("sender.test", "bob", NOON);
    let later = NOON + Duration::days(2);
    assert!(rewriter.verify(&local_part, NOON + Duration::DAY));
    assert!(!rewriter.verify(&local_part, later));
    assert!(rewriter.verify_within(&local_part, later, 5));
    for useless_age in [0, 1001] {
        assert!(!rewriter.verify_within(&local_part, NOON, useless_age));
    }
}

#[test]
fn an_age_the_day_counter_cannot_tell_apart_is_refused() {
    for (days, is_allowed) in [(0, false), (1, true), (500, true), (501, false)] {
        assert_eq!(SenderRewriter::new(fresh_ring(), days).err(), (!is_allowed).then_some(InvalidMaxAge));
    }
}

#[test]
fn a_long_original_address_is_shortened_and_still_verifies() {
    let rewriter = fresh_rewriter();
    let long_local = "a".repeat(64);
    let long_domain = format!("{}.test", vec!["d".repeat(60); 4].join("."));
    let local_part = rewriter.local_part(&long_domain, &long_local, NOON);
    assert_eq!(local_part.len(), 51);
    assert!(rewriter.verify(&local_part, NOON));
    let other_local = rewriter.local_part(&long_domain, &format!("{}b", &long_local[1..]), NOON);
    let other_domain = rewriter.local_part(&format!("{long_domain}m"), &long_local, NOON);
    assert_ne!(shortened_digest(&local_part), shortened_digest(&other_local));
    assert_ne!(shortened_digest(&local_part), shortened_digest(&other_domain));
    let last = if local_part.ends_with('0') { '1' } else { '0' };
    assert!(!rewriter.verify(&format!("{}{last}", &local_part[..50]), NOON));
}

#[test]
fn an_original_address_that_is_not_plain_gets_the_short_form() {
    let rewriter = fresh_rewriter();
    let cases = [
        ("sender.test", "bob smith"),
        ("sender.test", "\"bob\""),
        ("sender.test", "b@b"),
        ("sender.test", "a..b"),
        ("sender.test", ".bob"),
        ("sender.test", "bob."),
        ("sender.test", "b=b"),
        ("sender.test", "björn"),
        ("sender.test", "日本語"),
        ("bücher.example", "bob"),
        ("[192.0.2.1]", "bob"),
    ];
    for (domain, original) in cases {
        let local_part = rewriter.local_part(domain, original, NOON);
        assert!(local_part.len() <= MAX_LOCAL_PART_LENGTH);
        assert!(rewriter.verify(&local_part, NOON), "{original:?}");
        let other = rewriter.local_part(domain, &format!("{original}{original}"), NOON);
        assert_ne!(shortened_digest(&local_part), shortened_digest(&other));
    }
}

#[test]
fn a_rotated_key_keeps_addresses_in_flight_valid() {
    let old_key = KeyRing::generate_key();
    let rewriter_of = |ring| SenderRewriter::new(ring, DEFAULT_MAX_AGE_DAYS).expect("a valid age");
    let before = rewriter_of(ring(&[(1, old_key.clone())], 1));
    let after = rewriter_of(ring(&[(1, old_key), (2, KeyRing::generate_key())], 2));
    let in_flight = before.local_part("sender.test", "bob", NOON);
    assert!(after.verify(&in_flight, NOON));
    assert!(!before.verify(&after.local_part("sender.test", "bob", NOON), NOON));
    assert!(!fresh_rewriter().verify(&in_flight, NOON));
}

#[test]
fn rewritten_addresses_are_recognized_in_any_case() {
    for (local_part, expected) in [
        ("SRS0=x", true),
        ("srs0=x", true),
        ("srs1=x", true),
        ("sr=x", false),
        ("srs2=x", false),
        ("", false),
        ("äää", false),
    ] {
        assert_eq!(is_rewritten(local_part), expected, "{local_part:?}");
    }
}
