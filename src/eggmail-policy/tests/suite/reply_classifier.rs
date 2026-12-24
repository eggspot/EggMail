use DeliveryClass::{
    Delivered, PermanentConfigurationProblem, PermanentContent, PermanentPolicy, PermanentRecipient, PermanentSender,
    SoftBounceMailboxFull, Transient, TransientGreylist, TransientThrottle,
};
use eggmail_policy::{DeliveryClass, EnhancedStatus, RemoteReply, SmtpStage, classify};
use eggmail_testkit::Random;

use crate::reply_samples::EVERY_SERVER;

const EVERY_CLASS: [DeliveryClass; 10] = [
    Delivered,
    Transient,
    TransientThrottle,
    TransientGreylist,
    PermanentRecipient,
    PermanentSender,
    PermanentPolicy,
    PermanentContent,
    SoftBounceMailboxFull,
    PermanentConfigurationProblem,
];
const EVERY_STAGE: [SmtpStage; 6] = [
    SmtpStage::Connect,
    SmtpStage::Handshake,
    SmtpStage::MailFrom,
    SmtpStage::RcptTo,
    SmtpStage::Data,
    SmtpStage::EndOfData,
];

fn class_of(code: u16, text: &str, stage: SmtpStage) -> DeliveryClass {
    classify(&RemoteReply { code, enhanced_code: None, text }, stage).class
}

#[test]
fn replies_of_real_servers_get_the_class_they_mean() {
    for (stage, code, enhanced_code, text, expected) in EVERY_SERVER.into_iter().flatten().copied() {
        let result = classify(&RemoteReply { code, enhanced_code, text }, stage);
        assert_eq!(result.class, expected, "{stage:?} {code} {enhanced_code:?} '{text}': {}", result.reason);
        assert!(!result.reason.is_empty());
    }
}

#[test]
fn the_samples_cover_every_class() {
    for class in EVERY_CLASS {
        assert!(EVERY_SERVER.into_iter().flatten().any(|sample| sample.4 == class), "no sample for {class:?}");
    }
}

#[test]
fn an_enhanced_code_at_the_start_of_the_text_counts_when_none_is_given_separately() {
    assert_eq!(class_of(550, "5.1.1 <x@y.example>: Recipient address rejected", SmtpStage::RcptTo), PermanentRecipient);
    assert_eq!(class_of(452, "4.2.2 anything at all", SmtpStage::RcptTo), SoftBounceMailboxFull);
}

#[test]
fn words_match_in_any_case() {
    assert_eq!(class_of(450, "4.2.0 GREYLISTED, COME BACK LATER", SmtpStage::RcptTo), TransientGreylist);
    assert_eq!(class_of(550, "USER UNKNOWN", SmtpStage::RcptTo), PermanentRecipient);
}

#[test]
fn a_reply_that_says_nothing_is_judged_by_its_code_and_stage() {
    assert_eq!(class_of(451, "", SmtpStage::RcptTo), Transient);
    let cases = [
        (SmtpStage::RcptTo, PermanentRecipient),
        (SmtpStage::MailFrom, PermanentSender),
        (SmtpStage::Data, PermanentContent),
        (SmtpStage::EndOfData, PermanentContent),
        (SmtpStage::Connect, PermanentPolicy),
        (SmtpStage::Handshake, PermanentConfigurationProblem),
    ];
    for (stage, expected) in cases {
        assert_eq!(class_of(550, "", stage), expected, "{stage:?}");
        assert_eq!(class_of(550, "no", stage), expected, "{stage:?}");
    }
}

#[test]
fn a_refused_sender_never_counts_against_the_recipient() {
    assert_eq!(class_of(550, "The sender domain does not exist", SmtpStage::MailFrom), PermanentSender);
}

#[test]
fn only_an_unknown_recipient_is_proven_gone() {
    for class in EVERY_CLASS {
        assert_eq!(class.proves_recipient_is_gone(), class == PermanentRecipient, "{class:?}");
    }
}

#[test]
fn a_full_mailbox_and_every_transient_class_are_no_permanent_failures() {
    let not_permanent = [Delivered, Transient, TransientThrottle, TransientGreylist, SoftBounceMailboxFull];
    for class in EVERY_CLASS {
        assert_eq!(class.is_permanent_failure(), !not_permanent.contains(&class), "{class:?}");
    }
}

#[test]
fn enhanced_codes_are_read() {
    for (text, class, subject, detail) in [("5.1.1", 5, 1, 1), ("4.7.650", 4, 7, 650), (" 2.0.0 ", 2, 0, 0)] {
        assert_eq!(EnhancedStatus::parse(text), Some(EnhancedStatus { class, subject, detail }), "{text}");
    }
}

#[test]
fn text_that_is_no_enhanced_code_is_not_read_as_one() {
    let texts = [
        "",
        "3.1.1",
        "5.1",
        "5.1.1.1",
        "5.a.1",
        "550",
        "5.1.1 trailing",
        "005.1.1",
        "5.1000.1",
        "5.1.1000",
        "5é.1.1",
        "5..1",
    ];
    for text in texts {
        assert_eq!(EnhancedStatus::parse(text), None, "{text}");
    }
}

#[test]
fn an_enhanced_code_counts_only_at_the_very_start_of_the_text() {
    let cases = [
        ("5.1.1 User unknown", true),
        ("  4.2.2 Mailbox full", true),
        ("5.1.1", true),
        ("User unknown 5.1.1", false),
        ("5.1.1x", false),
        ("version 4.2.0", false),
    ];
    for (text, expected) in cases {
        assert_eq!(EnhancedStatus::parse_leading(text).is_some(), expected, "{text}");
    }
}

#[test]
fn hostile_replies_always_get_a_class_that_fits_their_code() {
    let mut random = Random::new(0x5EED);
    for _ in 0..eggmail_testkit::accelerated::scaled(5_000) {
        let text = random.any_text(200);
        let enhanced_code = random.any_text(12);
        let code = u16::try_from(random.below(1_000)).expect("below 1000");
        let reply = RemoteReply { code, enhanced_code: Some(&enhanced_code), text: &text };
        let class = classify(&reply, *random.pick(&EVERY_STAGE)).class;
        let is_permanent = class.is_permanent_failure();
        assert!(!is_permanent || code / 100 == 5, "{code} {text:?} became {class:?}");
        assert!(class != Delivered || matches!(code / 100, 2 | 3), "{code} {text:?} became {class:?}");
    }
}
