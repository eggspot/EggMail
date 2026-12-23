use std::time::Duration;

use eggmail_core::EmailAddress;
use eggmail_policy::{RouteResult, SmtpStage};
use eggmail_smtp_client::{LocalFailure, Outcome, RecipientReply, SendReport, TlsSession};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::TlsInfo;
use eggmail_tls::{CertificateProblems, NegotiatedTls, PeerCertificate, PeerReport, TlsPolicyKind};

use super::{MAX_MESSAGE_CHARACTERS, answer_to, text_of, tls_info_of};
use crate::transmission::Attempted;

const ACCEPTED: Reply = Reply::fixed(250, Some("2.0.0"), "Accepted");
const NO_SUCH_USER: Reply = Reply::fixed(550, Some("5.1.1"), "No such user");
const TRY_LATER: Reply = Reply::fixed(451, Some("4.7.1"), "Try again later");

fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).expect("an address")
}

fn report(outcome: Outcome) -> SendReport {
    let reply_to = |recipient, reply| RecipientReply { recipient: address(recipient), reply };
    let recipients = vec![reply_to("taken@dest.example", ACCEPTED), reply_to("gone@dest.example", NO_SUCH_USER)];
    SendReport { recipients, outcome }
}

#[test]
fn each_recipient_gets_the_reply_that_decided_its_delivery() {
    use SmtpStage::{Data, EndOfData, MailFrom, RcptTo};
    let not_sent = |failure| report(Outcome::NotSent(failure));
    let answered = report(Outcome::Answered(ACCEPTED));
    let cases = [
        ("taken", answered.clone(), 250, EndOfData, true),
        ("gone", answered.clone(), 550, RcptTo, false),
        ("unanswered", answered, 250, EndOfData, false),
        ("taken", report(Outcome::Answered(TRY_LATER)), 451, EndOfData, false),
        ("taken", report(Outcome::DataRefused(TRY_LATER)), 451, Data, false),
        ("gone", report(Outcome::DataRefused(TRY_LATER)), 550, RcptTo, false),
        ("taken", report(Outcome::SenderRefused(TRY_LATER)), 451, MailFrom, false),
        ("taken", report(Outcome::NoRecipientAccepted), 451, EndOfData, false),
        ("taken", not_sent(LocalFailure::MessageTooLarge), 552, MailFrom, false),
        ("taken", not_sent(LocalFailure::SmtpUtf8NotOffered), 553, MailFrom, false),
        ("taken", not_sent(LocalFailure::EightBitNotOffered), 554, MailFrom, false),
        ("taken", not_sent(LocalFailure::MalformedMessage), 554, MailFrom, false),
    ];
    for (name, report, code, stage, is_delivery) in cases {
        let answer = answer_to(&address(&format!("{name}@dest.example")), &report, &[]);
        let actual = (answer.reply.code(), answer.stage, answer.is_delivery);
        assert_eq!(actual, (code, stage, is_delivery), "{name}: {report:?}");
    }
}

#[test]
fn a_recipient_left_out_of_the_transaction_gets_the_reason_even_when_the_others_are_delivered() {
    let recipient = address("пользователь@dest.example");
    let refused = [(recipient.clone(), Reply::fixed(553, Some("5.6.7"), "not without SMTPUTF8"))];
    let answer = answer_to(&recipient, &report(Outcome::Answered(ACCEPTED)), &refused);
    assert_eq!((answer.reply.code(), answer.stage, answer.is_delivery), (553, SmtpStage::RcptTo, false));
}

#[test]
fn a_reply_is_recorded_on_one_line_and_cut_between_characters_when_it_is_long() {
    assert_eq!(text_of(&NO_SUCH_USER), "550 5.1.1 No such user");
    assert_eq!(text_of(&Reply::new(421, None, "closing")), "421 closing");
    let lines = vec!["first".to_owned(), "second".to_owned()];
    assert_eq!(text_of(&Reply::with_lines(550, None, lines)), "550 first second");
    let long = text_of(&Reply::new(550, None, "ü".repeat(2 * MAX_MESSAGE_CHARACTERS)));
    assert_eq!(long.chars().count(), MAX_MESSAGE_CHARACTERS);
}

fn encrypted_session(is_verified: bool, problems: CertificateProblems) -> TlsSession {
    let certificate =
        PeerCertificate { subject: "CN=mx".to_owned(), issuer: "CN=ca".to_owned(), sha256: "ab".to_owned() };
    let peer = PeerReport {
        is_accepted: true,
        is_verified,
        failure: None,
        problems,
        certificate: Some(certificate),
        notes: Vec::new(),
    };
    let negotiated = NegotiatedTls { protocol: "TLSv1.3", cipher_suite: "TLS_AES_128_GCM_SHA256".to_owned() };
    TlsSession {
        negotiated: Some(negotiated),
        peer: Some(peer),
        was_offered: true,
        fell_back_to_plaintext: false,
    }
}

fn recorded(tls: Option<TlsSession>, fell_back_to_plaintext: bool) -> Option<TlsInfo> {
    let attempted = Attempted::answered(RouteResult::Delivered, SmtpStage::EndOfData, ACCEPTED);
    let policy = Some(TlsPolicyKind::Opportunistic);
    tls_info_of(&Attempted { tls, policy, fell_back_to_plaintext, duration: Duration::ZERO, ..attempted })
}

#[test]
fn the_recorded_tls_details_say_what_was_negotiated_and_whether_the_policy_verified_it() {
    let untrusted = CertificateProblems { has_untrusted_chain: true, ..CertificateProblems::default() };
    let tls = recorded(Some(encrypted_session(false, untrusted)), false).expect("the details of a session");
    assert!(tls.used && tls.start_tls_advertised && !tls.verified && !tls.plaintext_fallback);
    assert_eq!(tls.version.as_deref(), Some("TLSv1.3"));
    assert_eq!(tls.peer_subject.as_deref(), Some("CN=mx"));
    assert_eq!(tls.policy_errors.as_deref(), Some("RemoteCertificateChainErrors"));
    assert_eq!(tls.policy_applied.as_deref(), Some("Opportunistic"));

    let tls = recorded(Some(encrypted_session(true, CertificateProblems::default())), false).expect("details");
    assert!(tls.verified);
    assert_eq!(tls.policy_errors, None);
    assert_eq!(recorded(None, false), None);
}

#[test]
fn a_plaintext_session_after_a_broken_upgrade_is_recorded_as_one_that_offered_tls() {
    let tls = recorded(Some(TlsSession::default()), true).expect("the details of a session");
    assert!(!tls.used && tls.start_tls_advertised && tls.plaintext_fallback);
    let without_offer = TlsSession { fell_back_to_plaintext: true, ..TlsSession::default() };
    let tls = recorded(Some(without_offer), false).expect("the details of a session");
    assert!(!tls.used && !tls.start_tls_advertised && tls.plaintext_fallback);
    let tls = recorded(Some(TlsSession::default()), false).expect("the details of a session");
    assert!(!tls.used && !tls.start_tls_advertised && !tls.plaintext_fallback);
}
