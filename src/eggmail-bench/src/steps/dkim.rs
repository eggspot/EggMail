use std::sync::Arc;

use eggmail_core::SystemClock;
use eggmail_dkim::hashing::BodyHash;
use eggmail_dkim::{Canonicalization, DkimSigner, DkimVerifier, SignerOptions, SigningKey, VerifierOptions, dns_record};
use eggmail_testkit::StaticDns;

use crate::Result;
use crate::measure::Bench;

const HEAD: &str = "From: Alice <alice@example.com>\r\nTo: Bob <bob@example.net>\r\nSubject: Benchmark\r\n\
    Date: Mon, 12 Oct 2026 12:00:00 +0000\r\nMessage-ID: <bench@example.com>\r\nMIME-Version: 1.0\r\n\
    Content-Type: text/plain; charset=utf-8\r\n\r\n";

fn body_of(size: usize) -> String {
    let mut body = String::with_capacity(size + 80);
    for number in 0.. {
        if body.len() >= size {
            break;
        }

        body.push_str(&format!("Line {number} of the benchmark body with   some  spacing and words.  \r\n"));
    }

    body
}

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let key = SigningKey::generate()?;
    let dns = StaticDns::default();
    dns.txt("bench._domainkey.example.com", &dns_record::value(&key.public_key_base64()?));
    let clock = Arc::new(SystemClock);
    let signer = DkimSigner::new(SignerOptions::new("example.com", "bench"), key, clock.clone())?;
    let verifier = DkimVerifier::new(Arc::new(dns), clock, VerifierOptions::default());
    for (size, name) in [(1024, "1 KB"), (50 * 1024, "50 KB")] {
        let body = body_of(size);
        let message = format!("{HEAD}{body}").into_bytes();
        let signed = [signer.sign(&message)?, message.clone()].concat();
        assert!(verifier.verify(&signed).await.iter().all(|result| result.is_pass()), "the signature passes");
        bench
            .measure(&format!("dkim: sign {name}"), async || {
                signer.sign(&message).expect("a signature")
            })
            .await;
        bench
            .measure(&format!("dkim: verify {name}"), async || {
                verifier.verify(&signed).await
            })
            .await;
        for canonicalization in [Canonicalization::Relaxed, Canonicalization::Simple] {
            bench
                .measure(&format!("dkim: hash a {} body of {name}", canonicalization.name()), async || {
                    BodyHash::of(body.as_bytes(), canonicalization, None)
                })
                .await;
        }
    }

    Ok(())
}
