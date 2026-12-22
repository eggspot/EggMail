use eggmail_auth::arc::{ArcChainStatus, ArcFailure, ArcValidatorOptions};

use crate::arc::support::{
    HOPS, assert_fails, assert_passes, chain, chain_over, dns_of_all_hops, key_of, original, original_with_body,
    pass_changing_hop, pass_hop, replace_first, sealer, sealer_options, sealer_with, validate, validate_with,
};

#[tokio::test]
async fn a_message_without_arc_headers_has_no_chain() {
    let result = validate(&original()).await;

    assert_eq!(result.status, ArcChainStatus::None);
    assert_eq!(result.instance_count, 0);
}

#[tokio::test]
async fn our_chains_verify() {
    for hop_count in [1, 2, 5] {
        let message = chain(hop_count).await;
        let result = validate(&message).await;

        assert_passes(&result, &message);
        assert_eq!(result.instance_count, hop_count);
        assert_eq!(result.seal_domains, HOPS[..hop_count]);
        assert_eq!(result.oldest_passing_instance, Some(1));
    }
}

#[tokio::test]
async fn the_first_seal_says_none_and_later_ones_say_pass() {
    let first = chain(1).await;
    let second = pass_hop(&first, &sealer(HOPS[1])).await;

    assert!(first.starts_with("ARC-Seal: i=1; a=rsa-sha256; cv=none;"), "{first}");
    assert!(second.starts_with("ARC-Seal: i=2; a=rsa-sha256; cv=pass;"), "{second}");
}

#[tokio::test]
async fn an_oversigned_signature_fails_when_a_header_is_added_later() {
    let mut options = sealer_options(HOPS[0]);
    options.oversigns = true;
    let oversigned = pass_hop(&original(), &sealer_with(options, key_of(HOPS[0]))).await;
    let plain = chain(1).await;
    let with_second_subject = |message: &str| format!("Subject: injected\r\n{message}");

    assert_passes(&validate(&oversigned).await, &oversigned);
    let result = validate(&with_second_subject(&oversigned)).await;
    assert_fails(&result, ArcFailure::MessageSignatureMismatch, Some(1));
    assert!(validate(&with_second_subject(&plain)).await.is_pass());
}

#[tokio::test]
async fn a_hop_that_changes_the_message_before_sealing_becomes_the_oldest_pass() {
    let first = chain(1).await;
    let relabelled = pass_changing_hop(&first, &sealer(HOPS[1]), |message| {
        replace_first(message, "Subject: Test message", "Subject: [list] Test message")
    })
    .await;
    let result = validate(&relabelled).await;
    assert_passes(&result, &relabelled);
    assert_eq!(result.oldest_passing_instance, Some(2));

    let second = pass_hop(&first, &sealer(HOPS[1])).await;
    let with_footer = pass_changing_hop(&second, &sealer(HOPS[2]), |message| {
        format!("{message}\r\n-- \r\nlist footer\r\n")
    })
    .await;
    let last = pass_hop(&with_footer, &sealer(HOPS[3])).await;
    let result = validate(&last).await;
    assert_passes(&result, &last);
    assert_eq!(result.oldest_passing_instance, Some(3));
}

#[tokio::test]
async fn the_search_for_the_oldest_pass_can_be_switched_off() {
    let options = ArcValidatorOptions { finds_oldest_pass: false, ..ArcValidatorOptions::default() };

    let result = validate_with(&chain(3).await, &dns_of_all_hops(), options).await;

    assert!(result.is_pass());
    assert_eq!(result.oldest_passing_instance, None);
}

#[tokio::test]
async fn messages_of_unusual_shapes_keep_a_valid_chain() {
    let with_subject = |subject: &str| replace_first(&original(), "Subject: Test message", subject);
    let messages = [
        original_with_body(""),
        original_with_body("no final newline"),
        original_with_body("trailing   spaces   \r\n\r\n\r\n"),
        original_with_body("tabs\tin\tbody\r\n"),
        original_with_body(&format!("{}\r\n", "x".repeat(5000))),
        with_subject("Subject: folded\r\n subject with   spaces\r\n\tand tab"),
        with_subject("Subject: dup\r\nSubject: second subject"),
        "From: a@origin.example\r\n\r\n".to_owned(),
        "From: a@origin.example\r\nTo: b@c.example\r\n".to_owned(),
    ];
    for message in messages {
        let sealed = chain_over(message, 3).await;

        assert_passes(&validate(&sealed).await, &sealed);
    }
}
