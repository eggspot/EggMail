use std::time::Duration as MaxAge;

use eggmail_core::{EmailAddress, ids};
use eggmail_dsn::{BounceTokens, DestinationCheck, KeyRing};
use time::Duration;

use crate::support::{NOW, fresh_ring, ring};

const ONE_DAY: MaxAge = MaxAge::from_secs(24 * 60 * 60);
const TWO_WEEKS: MaxAge = MaxAge::from_secs(14 * 24 * 60 * 60);

fn fresh_tokens() -> BounceTokens {
    BounceTokens::new(fresh_ring())
}

fn some_token(tokens: &BounceTokens, destination: Option<&str>) -> String {
    tokens.local_part(ids::new_id(), ids::new_id(), NOW, destination)
}

fn replace_at(text: &str, position: usize, replacement: &str) -> String {
    format!("{}{replacement}{}", &text[..position], &text[position + 1..])
}

#[test]
fn a_token_fits_in_a_local_part_and_reads_back() {
    let tokens = fresh_tokens();
    let (tenant, domain) = (ids::new_id(), ids::new_id());
    for (destination, length) in [(None, 60), (Some("dest.example"), 63)] {
        let local_part = tokens.local_part(tenant, domain, NOW, destination);
        assert_eq!(local_part.len(), length);
        assert!(local_part.starts_with("b+"));
        assert!(local_part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'+'));
        let token = tokens.decode(&local_part, NOW + Duration::hours(30), TWO_WEEKS).expect("a current token");
        assert_eq!((token.tenant_id, token.issued_at, token.key_id), (tenant, NOW, 1));
        assert!(token.is_for_domain(domain));
        assert!(!token.is_for_domain(ids::new_id()));
        assert_eq!(token.destination_tag.is_some(), destination.is_some());
        let address = tokens.address(tenant, domain, "bounces.example.com", NOW, destination);
        assert_eq!(address, format!("{local_part}@bounces.example.com"));
        assert!(EmailAddress::parse(&address, false).is_ok());
        assert!(address.len() <= BounceTokens::max_address_length("bounces.example.com"));
    }
}

#[test]
fn the_longest_address_is_that_of_a_token_bound_to_a_destination() {
    let address = fresh_tokens().address(ids::new_id(), ids::new_id(), "b.example", NOW, Some("dest.example"));
    assert_eq!(BounceTokens::max_address_length("b.example"), address.len());
}

#[test]
fn the_destination_check_compares_normalized_domains() {
    use DestinationCheck::{Match, Mismatch};
    let cases = [
        ("dest.example", "dest.example", Match),
        ("dest.example", "DEST.Example", Match),
        ("dest.example", "dest.example.", Match),
        ("dest.example", " dest.example ", Match),
        ("Bücher.example", "xn--bcher-kva.example", Match),
        ("xn--bcher-kva.example", "BÜCHER.example", Match),
        ("dest.example", "other.example", Mismatch),
        ("dest.example", "sub.dest.example", Mismatch),
        ("dest.example", "dest.example.evil.example", Mismatch),
        ("dest.example", "", Mismatch),
    ];
    let tokens = fresh_tokens();
    for (issued_for, named, expected) in cases {
        let token = tokens.decode(&some_token(&tokens, Some(issued_for)), NOW, ONE_DAY).expect("a current token");
        assert_eq!(tokens.check_destination(&token, named), expected, "{issued_for:?} against {named:?}");
    }
}

#[test]
fn a_token_without_a_destination_says_nothing_about_one() {
    let tokens = fresh_tokens();
    for destination in [None, Some(""), Some("  ")] {
        let token = tokens.decode(&some_token(&tokens, destination), NOW, ONE_DAY).expect("a current token");
        assert_eq!(token.destination_tag, None);
        assert_eq!(tokens.check_destination(&token, "anything.example"), DestinationCheck::Unbound);
    }
}

#[test]
fn a_destination_tag_cannot_be_computed_from_another_installations_token() {
    let tag = |tokens: BounceTokens| {
        let token = tokens.decode(&some_token(&tokens, Some("dest.example")), NOW, ONE_DAY);
        token.expect("a current token").destination_tag
    };
    assert_ne!(tag(fresh_tokens()), tag(fresh_tokens()));
}

#[test]
fn a_changed_character_is_rejected() {
    let tokens = fresh_tokens();
    for destination in [None, Some("dest.example")] {
        let local_part = some_token(&tokens, destination);
        for position in 2..local_part.len() {
            let other = if &local_part[position..=position] == "a" { "b" } else { "a" };
            let changed = replace_at(&local_part, position, other);
            assert_eq!(tokens.decode(&changed, NOW, ONE_DAY), None, "changed at {position}");
        }

        for changed in [
            format!("{local_part}a"),
            local_part[..local_part.len() - 1].to_owned(),
            format!("x+{}", &local_part[2..]),
            "b+".to_owned(),
            "b".to_owned(),
            String::new(),
            "b+!!!!".to_owned(),
        ] {
            assert_eq!(tokens.decode(&changed, NOW, ONE_DAY), None, "{changed:?}");
        }
    }
}

#[test]
fn a_token_cannot_be_turned_into_one_of_the_other_kind() {
    let tokens = fresh_tokens();
    let (unbound, bound) = (some_token(&tokens, None), some_token(&tokens, Some("dest.example")));
    assert_eq!(tokens.decode(&replace_at(&unbound, 2, &bound[2..3]), NOW, ONE_DAY), None);
    assert_eq!(tokens.decode(&replace_at(&bound, 2, &unbound[2..3]), NOW, ONE_DAY), None);
}

#[test]
fn a_token_whose_case_was_folded_by_another_mail_system_still_reads() {
    let tokens = fresh_tokens();
    let local_part = some_token(&tokens, None);
    let folded = local_part.to_ascii_uppercase();
    assert_eq!(tokens.decode(&folded, NOW, ONE_DAY), tokens.decode(&local_part, NOW, ONE_DAY));
    assert!(tokens.decode(&folded, NOW, ONE_DAY).is_some());
}

#[test]
fn a_letter_that_only_looks_like_a_base32_letter_is_no_second_spelling() {
    let tokens = fresh_tokens();
    for (letter, look_alike) in [('k', "\u{212A}"), ('i', "\u{130}"), ('s', "\u{17F}")] {
        let (local_part, position) = (0..200)
            .map(|_| some_token(&tokens, None))
            .find_map(|token| token[2..].find(letter).map(|position| (token.clone(), position + 2)))
            .expect("one of many tokens has the letter");
        assert!(tokens.decode(&local_part, NOW, ONE_DAY).is_some());
        assert_eq!(tokens.decode(&replace_at(&local_part, position, look_alike), NOW, ONE_DAY), None);
    }
}

#[test]
fn a_token_that_is_too_old_or_from_the_future_or_from_a_stranger_is_rejected() {
    let tokens = fresh_tokens();
    let local_part = some_token(&tokens, None);
    let is_accepted = |after: Duration| tokens.decode(&local_part, NOW + after, TWO_WEEKS).is_some();
    assert!(is_accepted(Duration::days(14)));
    assert!(!is_accepted(Duration::days(14) + Duration::SECOND));
    assert!(is_accepted(Duration::hours(-1)));
    assert!(!is_accepted(Duration::hours(-5)));
    assert_eq!(fresh_tokens().decode(&local_part, NOW, ONE_DAY), None);
}

#[test]
fn a_retired_key_reads_its_tokens_until_it_is_dropped() {
    let (old_key, new_key) = (KeyRing::generate_key(), KeyRing::generate_key());
    let shared = ring(&[(1, old_key.clone())], 1);
    let tokens = BounceTokens::new(shared.clone());
    let from_old_key = some_token(&tokens, Some("example.net"));

    shared.replace(&[(1, old_key), (2, new_key.clone())], 2).expect("a valid ring");
    assert_eq!((tokens.active_key_id(), shared.key_ids()), (2, vec![1, 2]));
    let from_new_key = some_token(&tokens, Some("example.net"));
    for (local_part, key_id) in [(&from_old_key, 1), (&from_new_key, 2)] {
        let token = tokens.decode(local_part, NOW, TWO_WEEKS).expect("a token of a key in the ring");
        assert_eq!(token.key_id, key_id);
        assert_eq!(tokens.check_destination(&token, "example.net"), DestinationCheck::Match);
    }

    let old_token = tokens.decode(&from_old_key, NOW, TWO_WEEKS).expect("a token of a key in the ring");
    shared.replace(&[(2, new_key)], 2).expect("a valid ring");
    assert_eq!(tokens.decode(&from_old_key, NOW, TWO_WEEKS), None);
    assert_eq!(tokens.check_destination(&old_token, "example.net"), DestinationCheck::Mismatch);
    assert!(tokens.decode(&from_new_key, NOW, TWO_WEEKS).is_some());
}
