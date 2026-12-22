use eggmail_smtp_protocol::{Reply, SessionRules, SessionState, Verb, replies};

const SUBMISSION: SessionRules = SessionRules {
    offers_start_tls: true,
    offers_auth: true,
    allows_insecure_auth: false,
    mail_requires_tls: true,
    mail_requires_auth: true,
    max_recipients: 2,
};

const OPEN: SessionRules =
    SessionRules { offers_auth: false, mail_requires_tls: false, mail_requires_auth: false, ..SUBMISSION };

fn assert_refused(state: &SessionState, verb: Verb, reply: Reply) {
    assert_eq!(state.check(verb), Err(reply), "{verb:?}");
}

#[test]
fn a_submission_goes_through_tls_and_authentication_to_mail() {
    let mut state = SessionState::new(SUBMISSION, false);
    assert_refused(&state, Verb::Mail, replies::BAD_SEQUENCE);
    assert_refused(&state, Verb::StartTls, replies::BAD_SEQUENCE);
    state.greet(true);
    assert!(state.used_ehlo());
    assert_refused(&state, Verb::Mail, replies::TLS_REQUIRED);
    assert_refused(&state, Verb::Auth, replies::AUTH_NEEDS_TLS);
    assert_eq!(state.check(Verb::StartTls), Ok(()));

    state.start_over_encrypted();
    assert!(state.is_encrypted() && !state.used_ehlo());
    assert_refused(&state, Verb::Mail, replies::BAD_SEQUENCE);
    state.greet(true);
    assert_refused(&state, Verb::StartTls, replies::BAD_SEQUENCE);
    assert_refused(&state, Verb::Mail, replies::AUTH_REQUIRED);
    assert_eq!(state.check(Verb::Auth), Ok(()));

    state.authenticate();
    assert_refused(&state, Verb::Auth, replies::BAD_SEQUENCE);
    assert_eq!(state.check(Verb::Mail), Ok(()));
}

#[test]
fn a_transaction_needs_a_sender_then_recipients_then_content() {
    let mut state = SessionState::new(OPEN, false);
    state.greet(false);
    assert!(!state.used_ehlo());
    for verb in [Verb::Rcpt, Verb::Data, Verb::Bdat] {
        assert_refused(&state, verb, replies::BAD_SEQUENCE);
    }

    state.begin_transaction();
    assert_refused(&state, Verb::Mail, replies::BAD_SEQUENCE);
    assert_refused(&state, Verb::StartTls, replies::BAD_SEQUENCE);
    assert_refused(&state, Verb::Data, replies::NO_VALID_RECIPIENTS);
    assert_refused(&state, Verb::Bdat, replies::NO_VALID_RECIPIENTS);
    state.add_recipient();
    assert_eq!(state.check(Verb::Rcpt), Ok(()));
    state.add_recipient();
    assert_refused(&state, Verb::Rcpt, replies::TOO_MANY_RECIPIENTS);
    assert_eq!((state.check(Verb::Data), state.check(Verb::Bdat)), (Ok(()), Ok(())));

    state.begin_chunking();
    for verb in [Verb::Rcpt, Verb::Data, Verb::Ehlo, Verb::Helo] {
        assert_refused(&state, verb, replies::BAD_SEQUENCE);
    }

    assert_eq!(state.check(Verb::Bdat), Ok(()));
    state.end_transaction();
    assert_eq!(state.check(Verb::Mail), Ok(()));
}

#[test]
fn a_new_greeting_ends_the_transaction() {
    let mut state = SessionState::new(OPEN, false);
    state.greet(true);
    state.begin_transaction();
    state.greet(true);
    assert_eq!(state.check(Verb::Mail), Ok(()));
}

#[test]
fn an_extension_that_is_not_offered_is_not_implemented() {
    let mut state = SessionState::new(SessionRules { offers_start_tls: false, ..OPEN }, false);
    state.greet(true);
    assert_refused(&state, Verb::StartTls, replies::NOT_IMPLEMENTED);
    assert_refused(&state, Verb::Auth, replies::NOT_IMPLEMENTED);
}

#[test]
fn a_connection_that_starts_encrypted_needs_no_start_tls() {
    let mut state = SessionState::new(SUBMISSION, true);
    state.greet(true);
    assert_refused(&state, Verb::StartTls, replies::BAD_SEQUENCE);
    assert_eq!(state.check(Verb::Auth), Ok(()));
}

#[test]
fn insecure_authentication_can_be_allowed() {
    let rules = SessionRules { allows_insecure_auth: true, mail_requires_tls: false, ..SUBMISSION };
    let mut state = SessionState::new(rules, false);
    state.greet(true);
    assert!(state.may_authenticate());
    assert_eq!(state.check(Verb::Auth), Ok(()));
}

#[test]
fn harmless_commands_are_always_allowed() {
    let state = SessionState::new(SUBMISSION, false);
    for verb in [Verb::Noop, Verb::Quit, Verb::Help, Verb::Vrfy, Verb::Expn, Verb::Rset, Verb::Helo, Verb::Ehlo] {
        assert_eq!(state.check(verb), Ok(()), "{verb:?}");
    }
}
