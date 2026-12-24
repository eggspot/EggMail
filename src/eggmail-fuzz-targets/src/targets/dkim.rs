use std::sync::{Arc, LazyLock};

use eggmail_dkim::{DkimStatus, DkimVerifier, KeyRecord, SigningKey, VerifierOptions, dns_record};
use eggmail_testkit::ManualClock;
use time::macros::datetime;

use crate::runtime::wait_for;
use crate::same_everywhere::SameEverywhere;
use crate::text::latin1;

const LONGEST_KEY_TEXT: usize = 20_000;

static VERIFIER: LazyLock<DkimVerifier> = LazyLock::new(|| {
    let key = SigningKey::generate().and_then(|key| key.public_key_base64()).expect("a new key");
    let dns = SameEverywhere::with_text(dns_record::value(&key));
    let clock = ManualClock::starting_at(datetime!(2026-10-12 12:00 UTC));
    DkimVerifier::new(Arc::new(dns), Arc::new(clock), VerifierOptions::default())
});

pub(crate) fn run(input: &[u8]) {
    let results = wait_for(VERIFIER.verify(input));
    assert!((1..=1024).contains(&results.len()), "{} results", results.len());
    for result in results {
        assert_ne!(result.status, DkimStatus::Pass, "a signature that nobody made passed");
        assert!(!result.reason.is_empty(), "a result without a reason");
    }

    let text = latin1(&input[..input.len().min(LONGEST_KEY_TEXT)]);
    let _ = KeyRecord::parse(&text);
    let _ = dns_record::parse_value(&text);
}
