use std::collections::HashSet;
use std::panic::catch_unwind;

use eggmail_fuzz_targets::corpus::seeds;
use eggmail_fuzz_targets::{TARGETS, dictionary, find, issued_local_parts};

use crate::every_target::TESTED;
use crate::support::corpus_name;

const PARSERS_OF_HOSTILE_INPUT: [&str; 23] = [
    "smtp-protocol",
    "smtp-session",
    "smtp-client",
    "mime",
    "message-builder",
    "eightbit-downgrade",
    "dkim",
    "spf",
    "auth-headers",
    "dmarc-aggregate",
    "dns-message",
    "dane",
    "mta-sts",
    "tls-rpt",
    "dsn-arf",
    "verp",
    "imap-command",
    "imported-mail",
    "calendar",
    "dav",
    "office-file",
    "passkey",
    "proxy-header",
];

#[test]
fn every_parser_of_hostile_input_has_a_target_and_every_target_is_tested() {
    let names: HashSet<&str> = TARGETS.iter().map(|target| target.name).collect();

    assert_eq!(names.len(), TARGETS.len());
    assert_eq!(names, HashSet::from(PARSERS_OF_HOSTILE_INPUT));
    assert_eq!(names, TESTED.iter().copied().collect());
}

#[test]
fn every_target_has_seeds_under_their_own_digest_and_a_dictionary() {
    for target in TARGETS {
        let seeds = seeds(target.name);

        assert!(seeds.len() >= 5, "{} has {} seeds", target.name, seeds.len());
        for seed in seeds {
            assert_eq!(seed.name, corpus_name(&seed.content), "{}", target.name);
            assert!(seed.content.len() <= target.max_length, "{}: {}", target.name, seed.name);
        }

        assert!(dictionary::tokens(target.name).len() >= 10, "{}", target.name);
    }
}

#[test]
fn the_bounce_addresses_of_the_corpus_are_the_ones_we_issue() {
    let seeds: Vec<String> =
        seeds("verp").into_iter().map(|seed| String::from_utf8_lossy(&seed.content).to_ascii_lowercase()).collect();

    let issued: Vec<&str> = issued_local_parts().collect();

    assert_eq!(issued.len(), 8);
    for local_part in issued {
        assert!(seeds.iter().any(|seed| seed.split('@').next() == Some(local_part)), "{local_part}");
    }
}

#[test]
fn the_planted_defects_are_only_found_by_name() {
    let crash = find("selftest-crash").expect("a planted crash");

    assert!(find("selftest-hang").is_some() && find("unknown").is_none());
    assert!(TARGETS.iter().all(|target| !target.name.starts_with("selftest")));
    (crash.run)(b"A");
    assert!(catch_unwind(|| (crash.run)(b"B")).is_err());
}
