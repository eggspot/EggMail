use eggmail_auth::arc::{
    ArcChainStatus, ArcHeaderKind, ArcMessageSignature, ArcResults, ArcSeal, SealOutcome,
};
use eggmail_testkit::Random;

use crate::arc::support::{HOPS, SplitMessage, chain, is_arc, original, results, sealer, validate};

const ALPHABET: &str = "abcdefghijklmnopqrstuvwxyz0123456789;=:. \t\r\n-_/+AB";

fn change_character(random: &mut Random, text: &mut String, range: std::ops::Range<usize>) {
    let position = random.in_range(range);
    let replacement = random.text(ALPHABET, 1);
    match random.below(3) {
        0 => text.replace_range(position..=position, ""),
        1 => text.insert_str(position, &replacement),
        _ => text.replace_range(position..=position, &replacement),
    }
}

#[tokio::test]
async fn changed_arc_headers_almost_never_pass() {
    let valid = chain(3).await;
    let mut random = Random::new(8617);
    let mut pass_count = 0;
    for _ in 0..600 {
        let mut message = SplitMessage::of(&valid);
        let arc_positions: Vec<usize> =
            (0..message.fields.len()).filter(|i| is_arc(&message.fields[*i])).collect();
        let field = &mut message.fields[*random.pick(&arc_positions)];
        let original_field = field.clone();
        let value_start = field.find(':').expect("a colon") + 1;
        for _ in 0..random.in_range(1..4) {
            let end = field.len() - 2;
            change_character(&mut random, field, value_start..end);
        }

        if *field == original_field {
            continue;
        }

        let result = validate(&message.joined()).await;
        if result.is_pass() {
            pass_count += 1;
            assert_eq!(result.instance_count, 3);
        }
    }

    assert!(pass_count < 120, "{pass_count} changed chains passed");
}

#[tokio::test]
async fn random_arc_headers_never_pass() {
    let mut random = Random::new(17);
    for _ in 0..500 {
        let headers: String = (0..random.in_range(1..8))
            .map(|_| {
                let length = random.below(80);
                format!("{}: {}\r\n", random.pick(&ArcHeaderKind::ALL).name(), random.text(ALPHABET, length))
            })
            .collect();

        assert!(!validate(&(headers + &original())).await.is_pass());
    }
}

#[test]
fn random_header_values_are_read_or_refused() {
    let mut random = Random::new(99);
    for _ in 0..5_000 {
        let length = random.below(120);
        let value = if random.chance(2) { random.text(ALPHABET, length) } else { random.any_text(length) };

        let _ = ArcSeal::parse_value(&value);
        let _ = ArcMessageSignature::parse_value(&value);
        if let Ok(results) = ArcResults::parse_value(&value) {
            assert!((1..=50).contains(&results.instance));
        }
    }
}

#[tokio::test]
async fn a_changed_message_is_sealed_with_the_status_of_its_chain() {
    let valid = chain(2).await;
    let sealer = sealer(HOPS[2]);
    let mut random = Random::new(5);
    for _ in 0..300 {
        let mut message = valid.clone();
        for _ in 0..random.in_range(1..4) {
            let end = message.len() - 1;
            change_character(&mut random, &mut message, 0..end);
        }

        let incoming = validate(&message).await;
        let outcome = sealer.seal(message.as_bytes(), &results("mx.c.example; none"), &incoming);

        if let Ok(SealOutcome::Sealed { headers, chain_status, .. }) = outcome {
            assert_eq!(chain_status, incoming.status);
            let sealed = String::from_utf8(headers).expect("ASCII headers") + &message;
            let result = validate(&sealed).await;
            let has_failed = result.status == ArcChainStatus::Fail;
            assert_eq!(has_failed, incoming.status == ArcChainStatus::Fail, "{}\n{sealed}", result.reason);
        }
    }
}
