use std::sync::Arc;

use eggmail_auth::arc::{
    ArcChainResult, ArcChainStatus, ArcFailure, ArcSealError, ArcSealer, ArcSealerOptions, NotSealedReason,
    SealOutcome,
};
use eggmail_auth::authentication_results::AuthenticationResults;
use eggmail_dkim::{DkimError, SigningKey};
use eggmail_testkit::ManualClock;

use crate::arc::support::{
    HOPS, NOW, SELECTOR, SplitMessage, assert_fails, assert_passes, chain, key_of, original, replace_first, results,
    results_of_hop, sealed_headers, sealer, sealer_options, sealer_with, validate,
};

const MAX_LINE_LENGTH: usize = 78;

fn seal_first(message: &str, authentication_results: &str) -> Result<SealOutcome, ArcSealError> {
    let chain = ArcChainResult::without_sets();
    sealer(HOPS[0]).seal(message.as_bytes(), &results(authentication_results), &chain)
}

fn chain_result(status: ArcChainStatus, instance_count: usize) -> ArcChainResult {
    ArcChainResult { status, instance_count, ..ArcChainResult::default() }
}

#[test]
fn the_new_set_is_seal_then_message_signature_then_results() {
    let outcome = seal_first(&original(), "mx.a.example; spf=pass smtp.mailfrom=alice@origin.example");

    let SealOutcome::Sealed { instance, chain_status, headers } = outcome.expect("a sealed message") else {
        panic!("the message was not sealed");
    };
    let headers = String::from_utf8(headers).expect("ASCII headers");
    let fields = SplitMessage::of(&headers).fields;
    assert_eq!((instance, chain_status), (1, ArcChainStatus::None));
    assert_eq!(fields.len(), 3);
    assert!(fields[0].starts_with("ARC-Seal: i=1;"));
    assert!(fields[1].starts_with("ARC-Message-Signature: i=1;"));
    assert!(fields[2].starts_with("ARC-Authentication-Results: i=1; mx.a.example; spf=pass"));
    assert!(headers.ends_with("\r\n"));
    assert!(headers.lines().all(|line| line.len() <= MAX_LINE_LENGTH), "{headers}");
}

#[tokio::test]
async fn long_results_are_folded_between_words_and_still_verify() {
    const REASON: &str = "\"a quoted reason with several spaces inside it so folding must not split it\"";
    let text = format!(
        "mx.a.example; spf=pass smtp.mailfrom=alice@origin.example smtp.helo=client.example.org; \
         dkim=pass header.d=origin.example header.s=selector1 header.b=Xb4F5k6S; \
         dmarc=pass reason={REASON} header.from=origin.example policy.p=reject"
    );

    let headers = sealed_headers(seal_first(&original(), &text).expect("a sealed message"));

    let unfolded = headers.replace("\r\n\t", " ");
    assert!(headers.contains("\r\n\t"));
    assert!(unfolded.contains(&format!("ARC-Authentication-Results: i=1; {text}\r\n")), "{unfolded}");
    let message = headers + &original();
    assert_passes(&validate(&message).await, &message);
}

#[test]
fn a_server_without_results_seals_none() {
    let headers = sealed_headers(seal_first(&original(), "mx.a.example; none").expect("a sealed message"));

    assert!(headers.ends_with("ARC-Authentication-Results: i=1; mx.a.example; none\r\n"), "{headers}");
}

#[test]
fn sealing_twice_at_the_same_time_gives_the_same_headers() {
    let seal = || sealed_headers(seal_first(&original(), "mx.a.example; none").expect("a sealed message"));

    let headers = seal();

    assert_eq!(headers, seal());
    assert_eq!(headers.matches(&format!("t={};", NOW.unix_timestamp())).count(), 2);
}

#[tokio::test]
async fn a_failed_chain_gets_a_fail_set_that_never_verifies() {
    let tampered = replace_first(&chain(2).await, "Hello,", "Hullo,");
    let incoming = validate(&tampered).await;
    let results = results_of_hop(HOPS[2], &incoming);

    let outcome = sealer(HOPS[2]).seal(tampered.as_bytes(), &results, &incoming).expect("a seal outcome");

    assert!(matches!(outcome, SealOutcome::Sealed { instance: 3, chain_status: ArcChainStatus::Fail, .. }));
    let result = validate(&(sealed_headers(outcome) + &tampered)).await;
    assert_fails(&result, ArcFailure::ChainFailedUpstream, Some(3));
}

#[tokio::test]
async fn a_chain_already_marked_failed_is_not_extended() {
    let tampered = replace_first(&chain(1).await, "Hello,", "Hullo,");
    let incoming = validate(&tampered).await;
    let first_failure = sealer(HOPS[1])
        .seal(tampered.as_bytes(), &results_of_hop(HOPS[1], &incoming), &incoming)
        .expect("a seal outcome");
    let failed = sealed_headers(first_failure) + &tampered;
    let incoming = validate(&failed).await;

    let outcome = sealer(HOPS[2]).seal(failed.as_bytes(), &results("mx.c.example; arc=fail"), &incoming);

    assert_eq!(outcome, Ok(SealOutcome::NotSealed(NotSealedReason::ChainAlreadyMarkedFailed)));
}

#[test]
fn a_failed_chain_without_a_next_instance_is_not_extended() {
    let failed = ArcChainResult::failed(ArcFailure::MalformedHeader, "malformed");
    let cases = [
        ("ARC-Seal: i=x; cv=pass\r\n", NotSealedReason::UnreadableInstance),
        ("ARC-Seal: i=50; cv=pass\r\n", NotSealedReason::InstanceLimitReached),
        ("ARC-Seal: i=4; cv=fail\r\nARC-Seal: i=2; cv=pass\r\n", NotSealedReason::ChainAlreadyMarkedFailed),
    ];
    for (headers, reason) in cases {
        let message = format!("{headers}{}", original());
        let outcome = sealer(HOPS[0]).seal(message.as_bytes(), &results("mx.a.example; none"), &failed);

        assert_eq!(outcome, Ok(SealOutcome::NotSealed(reason)), "{headers}");
        assert!(!reason.to_string().is_empty());
    }
}

#[tokio::test]
async fn a_chain_result_of_another_message_is_refused() {
    let sealed = chain(2).await;
    let cases = [
        (sealed.clone(), chain_result(ArcChainStatus::Pass, 1)),
        (sealed, chain_result(ArcChainStatus::None, 0)),
        (original(), chain_result(ArcChainStatus::Pass, 1)),
        (original(), chain_result(ArcChainStatus::Pass, 0)),
    ];
    for (message, chain) in cases {
        let outcome = sealer(HOPS[2]).seal(message.as_bytes(), &results("mx.c.example; none"), &chain);

        assert_eq!(outcome, Err(ArcSealError::ChainMismatch), "{chain:?}");
    }
}

#[test]
fn messages_and_results_that_cannot_be_sealed_are_refused() {
    let without_from = seal_first("Subject: x\r\n\r\nbody\r\n", "mx.a.example; none");
    let too_many_headers = seal_first(&("X: y\r\n".repeat(1025) + &original()), "mx.a.example; none");
    let nameless = AuthenticationResults::new(" ");
    let without_server =
        sealer(HOPS[0]).seal(original().as_bytes(), &nameless, &ArcChainResult::without_sets());

    assert_eq!(without_from, Err(ArcSealError::Signing(DkimError::MissingFrom)));
    assert_eq!(too_many_headers, Err(ArcSealError::Signing(DkimError::TooManyHeaders)));
    assert_eq!(without_server, Err(ArcSealError::MissingAuthservId));
}

#[test]
fn invalid_sealer_options_are_refused() {
    let with_header = |name: &str| ArcSealerOptions {
        signed_headers: vec![name.to_owned()],
        ..sealer_options(HOPS[0])
    };
    let cases = [
        (ArcSealerOptions::new("not a domain", SELECTOR), DkimError::InvalidDomain),
        (ArcSealerOptions::new(HOPS[0], "bad selector"), DkimError::InvalidSelector),
        (with_header("ARC-Seal"), DkimError::InvalidHeaderName("ARC-Seal".to_owned())),
        (with_header("Bad Name"), DkimError::InvalidHeaderName("Bad Name".to_owned())),
    ];
    for (options, expected) in cases {
        let sealer = ArcSealer::new(options, key_of(HOPS[0]), Arc::new(ManualClock::starting_at(NOW)));

        assert_eq!(sealer.err(), Some(expected));
    }
}

#[tokio::test]
async fn a_sealer_works_with_a_key_read_from_pem() {
    let pem = key_of(HOPS[0]).to_pem().expect("a PEM key");
    let sealer = sealer_with(sealer_options(HOPS[0]), SigningKey::from_pem(&pem).expect("the same key"));

    let outcome =
        sealer.seal(original().as_bytes(), &results("mx.a.example; none"), &ArcChainResult::without_sets());

    let message = sealed_headers(outcome.expect("a sealed message")) + &original();
    assert_passes(&validate(&message).await, &message);
    assert_eq!((sealer.domain(), sealer.selector()), (HOPS[0], SELECTOR));
}
