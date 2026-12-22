use std::sync::Arc;

use eggmail_auth::arc::{ArcFailure, ArcHeaderKind, ArcValidatorOptions};
use eggmail_dkim::DkimFailure;
use eggmail_dkim::published_key::KeySizeLimits;
use eggmail_dns::RecordType;
use eggmail_testkit::StaticDns;

use crate::arc::support::{
    HOPS, SplitMessage, assert_fails, assert_passes, chain, dns_of, dns_of_all_hops, is_arc, key_name, key_of,
    pass_hop, replace_first, sealer_options, sealer_with, validate, validate_with,
};

fn placeholder_sets(instances: std::ops::RangeInclusive<usize>) -> String {
    instances
        .rev()
        .map(|i| {
            format!(
                "ARC-Seal: i={i}; a=rsa-sha256; cv=pass; d=a.example; s=arc1; b=AAAA\r\n\
                 ARC-Message-Signature: i={i}; a=rsa-sha256; d=a.example; s=arc1; h=from; bh=AAAA; b=AAAA\r\n\
                 ARC-Authentication-Results: i={i}; mx.a.example; none\r\n"
            )
        })
        .collect()
}

#[tokio::test]
async fn changed_messages_and_headers_fail() {
    let message = chain(3).await;
    let cases = [
        ("This is the body.", "This is the BODY.", ArcFailure::BodyHashMismatch, Some(3)),
        ("Subject: Test message", "Subject: Other", ArcFailure::MessageSignatureMismatch, Some(3)),
        (
            "ARC-Authentication-Results: i=1; mx.a.example; spf=pass",
            "ARC-Authentication-Results: i=1; mx.a.example; spf=fail",
            ArcFailure::SealMismatch,
            Some(3),
        ),
        (
            "ARC-Authentication-Results: i=3; mx.c.example; spf=pass",
            "ARC-Authentication-Results: i=3; mx.c.example; spf=none",
            ArcFailure::SealMismatch,
            Some(3),
        ),
        (
            "ARC-Message-Signature: i=1; a=rsa-sha256;",
            "ARC-Message-Signature: i=1; a=rsa-sha256; x=1;",
            ArcFailure::SealMismatch,
            Some(3),
        ),
        ("cv=pass", "cv=none", ArcFailure::InvalidChainValidationStatus, Some(3)),
        ("cv=none", "cv=pass", ArcFailure::InvalidChainValidationStatus, Some(1)),
        ("cv=pass", "cv=fail", ArcFailure::ChainFailedUpstream, Some(3)),
        ("cv=pass", "cv=maybe", ArcFailure::MalformedHeader, None),
    ];
    for (find, replacement, failure, instance) in cases {
        let result = validate(&replace_first(&message, find, replacement)).await;

        assert_fails(&result, failure, instance);
    }
}

#[tokio::test]
async fn changes_to_unsigned_headers_do_not_matter() {
    let message = replace_first(&chain(2).await, "Received: from client", "Received: from someone-else");

    assert_passes(&validate(&message).await, &message);
}

#[tokio::test]
async fn removing_the_newest_set_leaves_a_valid_shorter_chain() {
    let mut message = SplitMessage::of(&chain(3).await);
    message.remove_set(3);

    let result = validate(&message.joined()).await;

    assert_passes(&result, &message.joined());
    assert_eq!(result.instance_count, 2);
}

#[tokio::test]
async fn removing_an_earlier_set_leaves_a_gap() {
    let complete = chain(3).await;
    for removed in [1, 2] {
        let mut message = SplitMessage::of(&complete);
        message.remove_set(removed);

        assert_fails(&validate(&message.joined()).await, ArcFailure::InstanceGap, Some(removed));
    }
}

#[tokio::test]
async fn every_set_needs_exactly_one_of_each_header() {
    let complete = chain(2).await;
    for kind in ArcHeaderKind::ALL {
        let mut message = SplitMessage::of(&complete);
        let position = message.position(&format!("{}: i=2;", kind.name()));

        let field = message.fields.remove(position);
        assert_fails(&validate(&message.joined()).await, ArcFailure::IncompleteSet, Some(2));

        message.fields.splice(0..0, [field.clone(), field]);
        assert_fails(&validate(&message.joined()).await, ArcFailure::DuplicateInstance, Some(2));
    }
}

#[tokio::test]
async fn the_order_of_the_headers_does_not_matter_but_their_instances_do() {
    let complete = chain(2).await;
    let message = SplitMessage::of(&complete);
    let (mut arc, rest): (Vec<String>, Vec<String>) =
        message.fields.iter().cloned().partition(|field| is_arc(field));
    arc.reverse();
    let reversed = SplitMessage { fields: [arc, rest].concat(), body: message.body };
    let swapped = complete.replace("i=1;", "i=X;").replace("i=2;", "i=1;").replace("i=X;", "i=2;");

    assert_passes(&validate(&reversed.joined()).await, &reversed.joined());
    assert!(validate(&swapped).await.failure.is_some());
}

#[tokio::test]
async fn a_seal_made_with_another_key_fails() {
    let impostor = sealer_with(sealer_options(HOPS[1]), key_of("stranger.example"));
    let message = pass_hop(&chain(1).await, &impostor).await;

    assert_fails(&validate(&message).await, ArcFailure::MessageSignatureMismatch, Some(2));
}

#[tokio::test]
async fn keys_that_cannot_be_used_fail_the_chain() {
    let message = chain(2).await;
    let cases = [
        (Some("v=DKIM1; k=rsa; p="), DkimFailure::KeyRevoked),
        (Some("v=DKIM1; k=rsa; p=@@@@"), DkimFailure::MalformedKeyRecord),
        (
            Some("v=DKIM1; k=ed25519; p=11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo="),
            DkimFailure::KeyTypeMismatch,
        ),
        (None, DkimFailure::KeyNotFound),
    ];
    for (record, failure) in cases {
        let dns = dns_of(&HOPS[1..2]);
        if let Some(record) = record {
            dns.txt(&key_name(HOPS[0]), record);
        }

        let result = validate_with(&message, &dns, ArcValidatorOptions::default()).await;

        assert_fails(&result, ArcFailure::UnusableKey(failure), Some(1));
        assert!(!result.is_transient());
    }
}

#[tokio::test]
async fn a_dns_failure_is_transient() {
    let dns = Arc::new(StaticDns::default());
    dns.fail(&key_name(HOPS[0]), RecordType::TXT);

    let result = validate_with(&chain(1).await, &dns, ArcValidatorOptions::default()).await;

    assert_fails(&result, ArcFailure::UnusableKey(DkimFailure::KeyDnsError), Some(1));
    assert!(result.is_transient());
}

#[tokio::test]
async fn configured_limits_are_enforced() {
    let defaults = ArcValidatorOptions::default;
    let sized = |min_bits: u32, max_bits: u32| ArcValidatorOptions {
        key_size_limits: KeySizeLimits { min_bits, max_bits },
        ..defaults()
    };
    let cases = [
        (sized(4096, 4096), ArcFailure::UnusableKey(DkimFailure::KeyTooSmall)),
        (sized(1024, 1024), ArcFailure::UnusableKey(DkimFailure::KeyTooLarge)),
        (ArcValidatorOptions { max_key_lookups: 2, ..defaults() }, ArcFailure::TooManyKeyLookups),
        (ArcValidatorOptions { max_header_length: 100, ..defaults() }, ArcFailure::HeaderTooLong),
        (ArcValidatorOptions { max_header_count: 5, ..defaults() }, ArcFailure::TooManyHeaders),
        (ArcValidatorOptions { max_instances: 3, ..defaults() }, ArcFailure::TooManyInstances),
    ];
    let message = chain(4).await;
    for (options, failure) in cases {
        assert_fails(&validate_with(&message, &dns_of_all_hops(), options).await, failure, None);
    }
}

#[tokio::test]
async fn unsupported_algorithms_fail() {
    let message = chain(1).await;
    for algorithm in ["a=ed25519-sha256", "a=rsa-sha1"] {
        let result = validate(&message.replace("a=rsa-sha256", algorithm)).await;

        assert_fails(&result, ArcFailure::UnsupportedAlgorithm, Some(1));
    }
}

#[tokio::test]
async fn fifty_sets_are_read_and_fifty_one_are_not() {
    let message = chain(1).await;

    let fifty = validate(&(placeholder_sets(2..=50) + &message)).await;
    assert_fails(&fifty, ArcFailure::BodyHashMismatch, Some(50));
    assert_eq!(fifty.instance_count, 50);

    let fifty_one = validate(&(placeholder_sets(2..=51) + &message)).await;
    assert_fails(&fifty_one, ArcFailure::TooManyInstances, None);
}

#[tokio::test]
async fn malformed_headers_fail_the_chain() {
    let fields = [
        "ARC-Seal: i=0; a=rsa-sha256; cv=none; d=a.example; s=arc1; b=AAAA",
        "ARC-Seal: i=01; a=rsa-sha256; cv=none; d=a.example; s=arc1; b=AAAA",
        "ARC-Seal: i=-1; a=rsa-sha256; cv=none; d=a.example; s=arc1; b=AAAA",
        "ARC-Seal: a=rsa-sha256; cv=none; d=a.example; s=arc1; b=AAAA",
        "ARC-Seal: i=1; i=1; a=rsa-sha256; cv=none; d=a.example; s=arc1; b=AAAA",
        "ARC-Seal: i=1; a=rsa-sha256; cv=none; d=a.example; s=arc1; h=from; b=AAAA",
        "ARC-Seal: i=1; a=rsa-sha256; cv=none; d=bad..domain; s=arc1; b=AAAA",
        "ARC-Seal: i=1; a=rsa-sha256; cv=none; d=a.example; s=arc1; b=!!!",
        "ARC-Message-Signature: i=1; a=rsa-sha256; d=a.example; s=arc1; h=from; bh=AAAA; l=5; b=AAAA",
        "ARC-Message-Signature: i=1; a=rsa-sha256; d=a.example; s=arc1; h=arc-seal; bh=AAAA; b=AAAA",
        "ARC-Message-Signature: i=1; a=rsa-sha256; d=a.example; s=arc1; bh=AAAA; b=AAAA",
        "ARC-Authentication-Results: mx.example; none",
        "ARC-Authentication-Results: i=1 mx.example",
        "ARC-Authentication-Results: i=1;",
        "ARC-Seal:",
    ];
    let message = chain(1).await;
    for field in fields {
        let result = validate(&format!("{field}\r\n{message}")).await;

        assert_fails(&result, ArcFailure::MalformedHeader, None);
    }
}

#[tokio::test]
async fn whitespace_inside_a_signature_value_is_ignored() {
    let message = chain(1).await;
    let start = message.find("b=").expect("a signature value") + "b=".len();
    let (head, value) = message.split_at(start);

    let refolded = format!("{head}\r\n\t {}  {}", &value[..4], &value[4..]);

    assert_passes(&validate(&refolded).await, &refolded);
}
