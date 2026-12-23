use std::collections::HashSet;

use eggmail_mime::validation::{MessageIssueCode, MessageValidation, MessageValidationOptions, validate};
use eggmail_mime::{
    Attachment, ExtractedContent, HeaderList, MessageBuilder, MimeAnomalies, MimeError, MimeLimits, MimeMessage,
};
use eggmail_testkit::finishes_within_a_minute;

use crate::corpus;
use crate::pipeline::run_everything;
use crate::support::{builder_options, mailbox, text_of};

fn extract(name: &str) -> ExtractedContent<'static> {
    ExtractedContent::extract(&MimeMessage::parse(corpus::message(name)), 1 << 20)
}

fn check(name: &str) -> MessageValidation {
    validate(corpus::message(name), &MimeLimits::default(), &MessageValidationOptions::default())
}

#[expect(clippy::print_stdout)]
fn run_the_corpus(limits: &MimeLimits) {
    for (name, raw) in corpus::all() {
        println!("{name}");
        let limits = *limits;
        finishes_within_a_minute(move || run_everything(raw, &limits));
    }
}

#[test]
fn the_corpus_has_99_different_messages() {
    let names: HashSet<&str> = corpus::all().iter().map(|(name, _)| *name).collect();
    assert_eq!((corpus::all().len(), names.len()), (99, 99));
}

#[test]
fn every_parser_handles_every_hostile_message() {
    run_the_corpus(&MimeLimits::default());
}

#[test]
fn strict_limits_hold_for_every_hostile_message() {
    run_the_corpus(&MimeLimits {
        max_header_bytes: 2048,
        max_header_count: 20,
        max_depth: 3,
        max_parts: 10,
        max_decoded_bytes: 4096,
        max_parameters: 4,
        max_addresses: 5,
        max_header_value_bytes: 512,
        ..MimeLimits::default()
    });
}

#[test]
fn a_bare_cr_does_not_start_a_new_header() {
    let headers = HeaderList::parse(corpus::message("bare-cr-header-injection"));
    assert!(headers.first_named("Bcc").is_none());
    assert!(headers.anomalies().has_any(MimeAnomalies::BARE_CR));
    assert!(check("bare-cr-header-injection").has_errors());
}

#[test]
fn line_ends_in_an_encoded_word_do_not_reach_a_stored_field_or_a_built_message() {
    let subject = extract("encoded-word-injection").subject.expect("a subject");
    assert!(!subject.contains(['\r', '\n']));

    let headers = HeaderList::parse(corpus::message("encoded-word-injection"));
    let decoded = headers.first_named("Subject").expect("a subject").decoded_value();
    assert!(decoded.contains('\n'));
    let mut builder = MessageBuilder::new(builder_options());
    builder.from = Some(mailbox(None, "a@example.com"));
    builder.subject = Some(decoded);
    assert!(matches!(builder.build(), Err(MimeError::HeaderInjection(_))));
}

#[test]
fn a_header_flood_is_cut_at_the_limit_and_the_body_is_still_found() {
    let headers = HeaderList::parse(corpus::message("ten-thousand-headers"));
    assert_eq!(headers.len(), 1000);
    assert!(headers.anomalies().has_any(MimeAnomalies::TOO_MANY_HEADERS));
    assert_eq!(text_of(headers.body()), "body");
}

#[test]
fn nesting_bombs_are_cut_at_the_depth_limit() {
    let max_depth = MimeLimits::default().max_depth;
    for name in ["five-thousand-nested-multiparts", "three-thousand-nested-messages"] {
        let message = MimeMessage::parse(corpus::message(name));
        assert!(message.anomalies().has_any(MimeAnomalies::MAX_DEPTH_EXCEEDED), "{name}");
        assert!(message.parts().all(|part| part.depth() <= max_depth), "{name}");
        assert!(message.part_count() <= max_depth + 2, "{name}");
    }
}

#[test]
fn a_part_flood_is_cut_at_the_limit() {
    let message = MimeMessage::parse(corpus::message("ten-thousand-parts"));
    assert_eq!(message.part_count(), 1000);
    assert!(message.anomalies().has_any(MimeAnomalies::TOO_MANY_PARTS));
}

#[test]
fn utf7_is_never_decoded() {
    let content = extract("utf7-in-base64");
    assert_eq!(content.text_body.as_deref(), Some("+2D3cAA-"));
    assert!(content.anomalies.has_any(MimeAnomalies::UNKNOWN_CHARSET));
}

#[test]
fn truncated_base64_yields_what_is_complete() {
    let sizes: Vec<usize> = extract("truncated-base64").attachments.iter().map(|file| file.size).collect();
    assert_eq!(sizes, [b"ABCDEFG".len()]);
}

#[test]
fn a_large_attachment_is_described_but_not_extracted() {
    let content = extract("two-megabytes-of-base64");
    let files: Vec<_> = content.attachments.iter().map(|file| (file.file_name.as_deref(), file.size)).collect();
    assert_eq!(files, [(Some("big.bin"), 27_000 * 57)]);
    assert_eq!(content.text_body, None);
}

#[test]
fn file_names_lose_control_characters_and_a_new_attachment_drops_the_path() {
    let names: Vec<String> = extract("file-names-with-paths-and-controls")
        .attachments
        .into_iter()
        .filter_map(|file| file.file_name)
        .collect();
    assert_eq!(names.len(), 2);
    for name in names {
        assert!(!name.contains(char::is_control), "{name:?}");
        let attachment = Attachment::new(&name, "application/zip", Vec::new()).expect("a valid attachment");
        assert!(!attachment.file_name().contains(['/', '\\']), "{name}");
    }
}

#[test]
fn every_repeated_singleton_header_is_reported() {
    let result = check("repeated-singletons");
    let repeated: Vec<_> = result
        .issues
        .iter()
        .filter(|issue| issue.code == MessageIssueCode::DuplicateSingletonHeader)
        .filter_map(|issue| issue.header_name)
        .collect();
    assert!(repeated.contains(&"Subject") && repeated.contains(&"From"), "{repeated:?}");
}

#[test]
fn a_message_that_was_received_thousands_of_times_is_a_loop() {
    assert!(check("five-thousand-received").has(MessageIssueCode::TooManyReceivedHeaders));
}
