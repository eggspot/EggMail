use eggmail_dkim::tag_list::InvalidTagList;
use eggmail_dkim::{InvalidKeyRecord, KeyRecord, dns_record};
use time::macros::datetime;

use crate::messages::{key, key_record};

#[test]
fn the_published_value_parses_back_to_the_public_key() {
    let value = key_record(key());
    let record = KeyRecord::parse(&value).expect("a key record");

    assert!(value.starts_with("v=DKIM1; k=rsa; p=MII"), "{value}");
    assert_eq!(record.key_type, "rsa");
    assert!(!record.is_revoked());
    assert_eq!(record.public_key, key().public_key().expect("a public key"));
}

#[test]
fn a_value_shown_as_quoted_strings_parses_too() {
    let value = key_record(key());
    let (first, second) = value.split_at(255);
    let record = dns_record::parse_value(&format!("\"{first}\" \"{second}\"")).expect("a key record");

    assert_eq!(record.public_key, key().public_key().expect("a public key"));
}

#[test]
fn quoted_strings_are_joined() {
    let cases = [
        ("\"abc\" \"def\"", "abcdef"),
        ("\"a\\\"b\"", "a\"b"),
        ("\"a\\\\b\"", "a\\b"),
        ("  plain text  ", "plain text"),
        ("\"unterminated", "unterminated"),
        ("\"\"", ""),
        ("junk \"in\" between \"quotes\"", "inquotes"),
    ];

    for (text, expected) in cases {
        assert_eq!(dns_record::join_quoted_strings(text), expected, "{text:?}");
    }
}

#[test]
fn record_names_and_selectors_are_built_for_the_domain() {
    assert_eq!(dns_record::name("example.com.", "sel"), "sel._domainkey.example.com");
    assert_eq!(dns_record::suggest_selector(datetime!(2026-10-12 0:00 UTC)), "egg202610");
    assert_eq!(dns_record::suggest_selector(datetime!(2026-01-31 23:00 -2)), "egg202602");
}

#[test]
fn flags_and_lists_are_read() {
    let text = "v=DKIM1; h=sha1:SHA256; k=RSA; n=hello world; p=; s=email:*; t=y:s";
    let record = KeyRecord::parse(text).expect("a key record");

    assert_eq!(record.key_type, "rsa");
    assert_eq!(record.hash_algorithms, Some(vec!["sha1".to_owned(), "sha256".to_owned()]));
    assert_eq!(record.service_types, Some(vec!["email".to_owned(), "*".to_owned()]));
    assert_eq!(record.flags, ["y", "s"]);
    assert!(record.is_testing());
    assert!(record.requires_exact_identity());
    assert!(record.is_revoked());
    assert!(record.allows_sha256());
    assert!(record.allows_email());
}

#[test]
fn a_list_too_long_to_read_permits_nothing() {
    let record = KeyRecord::parse(&format!("p=AAAA; h={}sha256", "x:".repeat(200))).expect("a key record");

    assert!(!record.allows_sha256());
}

#[test]
fn the_version_is_optional_and_checked_when_present() {
    assert!(KeyRecord::parse("k=rsa; p=AAAA").is_ok());
    assert_eq!(KeyRecord::parse("v=DKIM2; p=AAAA"), Err(InvalidKeyRecord::UnsupportedVersion));
}

#[test]
fn unusable_records_are_rejected_with_the_reason() {
    let too_long = format!("v=DKIM1; p={}", "A".repeat(8192));
    let large_key = format!("v=DKIM1; p={}", "A".repeat(2000));
    let cases: [(&str, InvalidKeyRecord); 10] = [
        ("", InvalidKeyRecord::MissingPublicKey),
        ("v=DKIM1", InvalidKeyRecord::MissingPublicKey),
        ("p", InvalidKeyRecord::MalformedTags(InvalidTagList::MissingEquals)),
        ("1=2", InvalidKeyRecord::MalformedTags(InvalidTagList::InvalidName)),
        ("v=DKIM1; p=AAAA; n=é", InvalidKeyRecord::MalformedTags(InvalidTagList::InvalidCharacter)),
        ("k=; p=AAAA", InvalidKeyRecord::InvalidKeyType),
        ("p=AAAA=B", InvalidKeyRecord::InvalidPublicKey),
        ("p=%%%", InvalidKeyRecord::InvalidPublicKey),
        (&large_key, InvalidKeyRecord::InvalidPublicKey),
        (&too_long, InvalidKeyRecord::TooLong),
    ];

    for (text, error) in cases {
        assert_eq!(KeyRecord::parse(text), Err(error), "{text:.40}");
    }
}

#[test]
fn a_folded_public_key_is_accepted() {
    let encoded = key().public_key_base64().expect("a public key");
    let lines: Vec<&str> =
        encoded.as_bytes().chunks(60).map(|line| str::from_utf8(line).expect("ASCII")).collect();
    let record = KeyRecord::parse(&format!("v=DKIM1; k=rsa; p={}", lines.join(" \r\n\t"))).expect("a key record");

    assert_eq!(record.public_key, key().public_key().expect("a public key"));
}
