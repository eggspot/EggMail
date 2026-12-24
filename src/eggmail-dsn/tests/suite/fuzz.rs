use std::time::Duration as MaxAge;

use eggmail_dsn::{BounceTokens, DestinationCheck, InboundReport, ReportContent};
use eggmail_testkit::Random;
use time::Duration;
use uuid::Uuid;

use crate::support::{NOW, bytes_of, failure_report, read_report, ring};

const MAX_AGE: MaxAge = MaxAge::from_secs(14 * 24 * 60 * 60);
const TENANT: Uuid = Uuid::from_u128(0x0192_a5c0_0000_7000_8000_0000_0000_0001);
const DOMAIN: Uuid = Uuid::from_u128(0x0192_a5c0_1111_7000_8000_0000_0000_000a);

struct Issued {
    local_part: String,
    is_current: bool,
    is_bound: bool,
}

fn issue(tokens: &BounceTokens) -> Vec<Issued> {
    let cases = [
        (Duration::ZERO, Some("gmail.com"), true),
        (Duration::ZERO, None, true),
        (Duration::days(-13), Some("bücher.example"), true),
        (Duration::minutes(50), Some("example.net"), true),
        (Duration::days(-15), Some("gmail.com"), false),
        (Duration::hours(3), None, false),
    ];
    let issue_one = |(age, destination, is_current): (Duration, Option<&str>, bool)| Issued {
        local_part: tokens.local_part(TENANT, DOMAIN, NOW + age, destination),
        is_current,
        is_bound: destination.is_some(),
    };
    cases.into_iter().map(issue_one).collect()
}

fn mutate(random: &mut Random, text: &str) -> String {
    let mut characters: Vec<char> = text.chars().collect();
    for _ in 0..random.in_range(1..4) {
        let position = random.below(characters.len());
        match random.below(5) {
            0 if characters.len() > 1 => {
                characters.remove(position);
            }
            1 => characters.insert(position, random.text("abz2789=+@\u{212A}\u{17F}", 1).remove(0)),
            2 => characters[position] = characters[position].to_ascii_uppercase(),
            _ => characters[position] = random.text("abcdefghijklmnopqrstuvwxyz234567", 1).remove(0),
        }
    }

    characters.into_iter().collect()
}

#[test]
fn only_issued_tokens_decode() {
    let tokens = BounceTokens::new(ring(&[(0, (0..32).map(|i| i * 7 + 1).collect()), (3, vec![0xF0; 32])], 0));
    let issued = issue(&tokens);
    let mut random = Random::new(8001);
    let mut decoded_count = 0;
    for _ in 0..60_000 {
        let text = match random.below(10) {
            0 => format!("b+{}", random.any_text(80)),
            _ => {
                let original = &random.pick(&issued).local_part;
                mutate(&mut random, original)
            }
        };
        let known = issued.iter().find(|token| token.local_part.eq_ignore_ascii_case(&text));
        let decoded = tokens.decode(&text, NOW, MAX_AGE);
        assert_eq!(decoded.is_some(), known.is_some_and(|token| token.is_current), "{text:?}");
        if let (Some(token), Some(known)) = (decoded, known) {
            decoded_count += 1;
            assert_eq!(token.tenant_id, TENANT);
            assert!(token.is_for_domain(DOMAIN));
            let check = tokens.check_destination(&token, "another.example");
            let expected = if known.is_bound { DestinationCheck::Mismatch } else { DestinationCheck::Unbound };
            assert_eq!(check, expected);
        }
    }

    assert!(decoded_count > 100, "only {decoded_count} tokens decoded");
}

fn texts_of(report: &InboundReport) -> Vec<String> {
    let texts = match &report.content {
        ReportContent::Unrecognized => vec![],
        ReportContent::DeliveryStatus(status) => {
            assert!(status.recipients.len() <= 100);
            let mut texts = vec![status.reporting_mta.clone(), status.original_message_id.clone()];
            for recipient in &status.recipients {
                assert!(!recipient.action.is_empty());
                texts.extend([
                    Some(recipient.action.clone()),
                    recipient.final_recipient.clone(),
                    recipient.original_recipient.clone(),
                    recipient.status.clone(),
                    recipient.diagnostic.clone(),
                    recipient.remote_mta.clone(),
                    recipient.will_retry_until.clone(),
                ]);
            }

            texts
        }
        ReportContent::Feedback(feedback) => vec![
            feedback.feedback_type.clone(),
            feedback.original_recipient.clone(),
            feedback.source_ip.clone(),
            feedback.original_message_id.clone(),
        ],
    };
    texts.into_iter().flatten().collect()
}

#[test]
fn a_damaged_report_gives_only_short_printable_text() {
    const PIECES: &[&[u8]] = &[
        b"\r\n",
        b"\n",
        b"\r",
        b"\0",
        b"\x1b",
        b"\r\n ",
        b"\r\n\r\n",
        b": ",
        b"; ",
        b"--FF",
        b"--FF--",
        b"\xff",
        b"\xc3\xa9",
        b"Action: failed\r\n",
        b"Action: delayed\r\n",
        b"Status: 5.1.1\r\n",
        b"Feedback-Type: abuse\r\n",
        b"Original-Rcpt-To: ",
        b"Final-Recipient: rfc822; ",
        b"Content-Type: message/rfc822\r\n",
        b"Content-Transfer-Encoding: base64\r\n",
    ];
    let complaint = b"Content-Type: multipart/report; report-type=feedback-report; boundary=FF\r\n\r\n--FF\r\n\
        Content-Type: message/feedback-report\r\n\r\nFeedback-Type: abuse\r\nOriginal-Rcpt-To: <victim@example.net>\r\n\
        Source-IP: 192.0.2.55\r\n\r\n--FF\r\nContent-Type: message/rfc822\r\n\r\nMessage-ID: <a@example.com>\r\n\r\n\
        body\r\n--FF--\r\n";
    let seeds = [bytes_of(&failure_report("550 5.1.1 No such user")), complaint.to_vec()];
    let mut random = Random::new(8002);
    let mut recognized_count = 0;
    for _ in 0..20_000 {
        let mut content = random.pick(&seeds).clone();
        for _ in 0..random.in_range(1..8) {
            let position = random.below(content.len());
            match random.below(3) {
                0 => {
                    let end = (position + random.in_range(1..40)).min(content.len());
                    content.drain(position..end);
                }
                1 => content[position] = random.byte(),
                _ => {
                    let piece = *random.pick(PIECES);
                    content.splice(position..position, piece.iter().copied());
                }
            }

            if content.is_empty() {
                content.push(b' ');
            }
        }

        let report = read_report(&content);
        recognized_count += usize::from(report.content != ReportContent::Unrecognized);
        for text in texts_of(&report) {
            assert!(!text.is_empty() && text.chars().count() <= 1024, "{text:?}");
            assert!(!text.chars().any(char::is_control), "{text:?}");
        }
    }

    assert!(recognized_count > 1000, "only {recognized_count} reports recognized");
}
