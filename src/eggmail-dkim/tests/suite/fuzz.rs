use eggmail_dkim::header_fields::HeaderFields;
use eggmail_dkim::signature::Signature;
use eggmail_dkim::tag_list::TagList;
use eggmail_dkim::{DkimResult, KeyRecord};
use eggmail_testkit::Random;

use crate::messages::{key, key_record, message, signature_field, signed_message, signer, verifier};

const FRAGMENTS: [&str; 39] = [
    "v",
    "=",
    "1",
    ";",
    " ",
    "\t",
    "\r\n",
    "\r\n ",
    "a",
    "rsa-sha256",
    "d",
    "example.com",
    "s",
    "sel",
    "h",
    "from:to",
    "bh",
    "b",
    "AAAA",
    "==",
    "p",
    "MIIB",
    "k",
    "t",
    "y",
    "x",
    "l",
    "999999999999999999999",
    "-",
    "_",
    "\0",
    "é",
    ":",
    "\"",
    "\\",
    ";;",
    "=;",
    "z",
    "dkim-signature",
];
const MAX_LENGTH: usize = 16 * 1024;

fn tag_like_text(random: &mut Random) -> String {
    (0..random.below(40)).map(|_| *random.pick(&FRAGMENTS)).collect()
}

fn random_input(random: &mut Random, max_length: usize) -> Vec<u8> {
    if random.chance(2) {
        let length = random.below(max_length);
        random.bytes(length)
    } else {
        tag_like_text(random).into_bytes()
    }
}

fn mutate(random: &mut Random, bytes: &mut Vec<u8>) {
    for _ in 0..random.in_range(1..5) {
        if bytes.is_empty() {
            return;
        }

        let position = random.below(bytes.len());
        match random.below(3) {
            0 => bytes[position] = random.byte(),
            1 => {
                bytes.remove(position);
            }
            _ => bytes.insert(position, random.byte()),
        }
    }
}

fn check_signature(field: &[u8]) {
    let value_start = field.iter().position(|b| *b == b':').map_or(0, |colon| colon + 1);
    let mut result = DkimResult::default();
    if let Ok(signature) = Signature::parse(field, value_start, MAX_LENGTH, &mut result) {
        assert!(signature.signature_range.start <= signature.signature_range.end);
        assert!(signature.signature_range.end <= field.len());
        assert!(!signature.signature.is_empty());
        assert_eq!(signature.body_hash.len(), 32);
        assert!(signature.signed_headers.iter().any(|name| name == "from"));
        assert!(result.domain.is_some() && result.selector.is_some());
    }
}

#[test]
fn tag_values_stay_inside_the_input() {
    let mut random = Random::new(1);

    for _ in 0..20_000 {
        let input = random_input(&mut random, 200);
        let start = random.below(input.len() + 1);
        if let Ok(list) = TagList::parse(&input, start, 16) {
            assert!(list.tags().len() <= 16);
            for tag in list.tags() {
                assert!(!tag.name.is_empty());
                assert_eq!(input[tag.untrimmed_value.clone()].trim_ascii(), tag.value);
            }
        }
    }
}

#[test]
fn random_and_changed_key_records_are_read_or_refused() {
    let mut random = Random::new(2);
    let real = format!("{}; t=y; h=sha256; s=email", key_record(key()));

    for _ in 0..20_000 {
        let _ = KeyRecord::parse(&String::from_utf8_lossy(&random_input(&mut random, 300)));
        let mut changed = real.clone().into_bytes();
        mutate(&mut random, &mut changed);
        let _ = KeyRecord::parse(&String::from_utf8_lossy(&changed));
    }
}

#[test]
fn random_and_changed_signatures_are_read_or_refused() {
    let mut random = Random::new(4);
    let real = signature_field(&signer(), &message());

    for _ in 0..20_000 {
        check_signature(format!("DKIM-Signature: {}", tag_like_text(&mut random)).as_bytes());
        let mut changed = real.trim_end().as_bytes().to_vec();
        mutate(&mut random, &mut changed);
        check_signature(&changed);
    }
}

#[test]
fn header_fields_and_the_body_cover_the_message_in_order() {
    let mut random = Random::new(6);

    for _ in 0..10_000 {
        let message = random_input(&mut random, 400);
        let Ok(headers) = HeaderFields::parse(&message, 64) else {
            continue;
        };
        let head: Vec<u8> = headers.fields().iter().flat_map(|field| field.raw()).copied().collect();
        assert!(headers.fields().len() <= 64);
        assert!(message.starts_with(&head));
        assert!(message.ends_with(headers.body()));
        assert!(message.len() - head.len() - headers.body().len() <= 2);
    }
}

#[tokio::test]
async fn truncated_messages_give_a_result() {
    let signed = signed_message();
    let verifier = verifier();

    for length in (0..signed.len()).step_by(7) {
        assert!(!verifier.verify(&signed.as_bytes()[..length]).await.is_empty());
    }
}

#[tokio::test]
async fn changed_messages_give_a_result() {
    let mut random = Random::new(12_345);
    let signed = signed_message();
    let verifier = verifier();

    for _ in 0..1500 {
        let mut changed = signed.clone().into_bytes();
        mutate(&mut random, &mut changed);
        assert!(!verifier.verify(&changed).await.is_empty());
    }
}
