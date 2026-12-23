use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use eggmail_dkim::{Canonicalization, SignerOptions, SigningKey, VerifierOptions};

use crate::messages::{dns_with_record, key_record, options, signature_field, signer_with, verifier_with, verify_one};

type Case = HashMap<String, String>;

fn cases() -> Vec<Case> {
    let cases: Vec<Case> =
        serde_json::from_str(include_str!("../fixtures/mimekit.json")).expect("the messages signed by MimeKit");
    assert!(cases.len() > 100, "only {} cases", cases.len());
    cases
}

fn key_of_the_fixtures() -> SigningKey {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../eggmail-auth/tests/fixtures/keys/test-rsa-2048.key");
    SigningKey::from_pem(&fs::read_to_string(path).expect("the test key")).expect("a usable key")
}

fn canonicalization(name: &str) -> Canonicalization {
    Canonicalization::parse(&name.to_lowercase()).expect("a canonicalization")
}

#[tokio::test]
async fn messages_signed_by_mimekit_verify() {
    let verifier = verifier_with(dns_with_record(&key_record(&key_of_the_fixtures())), VerifierOptions::default());
    for case in cases() {
        let message = &case["signedByMimeKit"];
        let result = verify_one(&verifier, message).await;
        assert!(result.is_pass(), "{}: {message}", result.reason);
    }
}

#[test]
fn our_signatures_are_the_ones_mimekit_accepted() {
    let key = key_of_the_fixtures();
    for case in cases() {
        for (field, oversigns) in [("oversignedByUs", true), ("signedByUs", false)] {
            let options = SignerOptions {
                header_canonicalization: canonicalization(&case["header"]),
                body_canonicalization: canonicalization(&case["body"]),
                oversigns,
                ..options()
            };
            let ours = signature_field(&signer_with(options, &key), &case["message"]);
            assert_eq!(ours, case[field], "{}/{} {}", case["header"], case["body"], case["message"]);
        }
    }
}
