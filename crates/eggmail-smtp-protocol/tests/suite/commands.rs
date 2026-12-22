use eggmail_core::EmailAddress;
use eggmail_smtp_protocol::{
    BodyType, Chunk, Command, CommandError, CommandOptions, MailParameters, RcptParameters, Verb,
};
use eggmail_testkit::Random;

fn parse(line: &str) -> Result<Command, CommandError> {
    Command::parse(line.as_bytes(), &CommandOptions::default())
}

fn email(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).expect("a valid address")
}

fn mail_parameters(line: &str) -> MailParameters {
    match parse(line) {
        Ok(Command::Mail { parameters, .. }) => parameters,
        other => panic!("{line:?} is {other:?}"),
    }
}

fn recipient(line: &str) -> EmailAddress {
    match parse(line) {
        Ok(Command::Rcpt { recipient, .. }) => recipient,
        other => panic!("{line:?} is {other:?}"),
    }
}

#[test]
fn greetings_are_read_with_the_name_of_the_client() {
    for name in ["client.example.com", "[192.0.2.1]", "[IPv6:2001:db8::1]", "my_host", "192.0.2.1", "bücher"] {
        let client_name = name.to_owned();
        assert_eq!(parse(&format!("EHLO {name}")), Ok(Command::Ehlo { client_name: client_name.clone() }));
        assert_eq!(parse(&format!("helo  {name} ")), Ok(Command::Helo { client_name }));
    }
}

#[test]
fn a_client_name_that_could_break_a_header_is_refused() {
    let long_name = "a".repeat(256);
    for name in ["", "a b", "a<b", "a>b", "a\"b", "a\\b", "a(b", "a)b", "[192.0.2.1", "[a b]", "a\tb", &long_name] {
        assert_eq!(parse(&format!("EHLO {name}")), Err(CommandError::Syntax), "{name:?}");
    }
}

#[test]
fn commands_without_arguments_refuse_them() {
    let cases = [
        ("DATA", Command::Data),
        ("rset", Command::Rset),
        ("Quit", Command::Quit),
        ("STARTTLS", Command::StartTls),
    ];
    for (word, command) in cases {
        assert_eq!(parse(word), Ok(command.clone()));
        assert_eq!(parse(&format!("{word}  ")), Ok(command));
        assert_eq!(parse(&format!("{word} now")), Err(CommandError::Syntax));
    }
}

#[test]
fn commands_with_free_text_ignore_it() {
    for (word, command) in
        [("NOOP", Command::Noop), ("HELP", Command::Help), ("VRFY", Command::Vrfy), ("EXPN", Command::Expn)]
    {
        assert_eq!(parse(word), Ok(command.clone()));
        assert_eq!(parse(&format!("{word} some text")), Ok(command));
    }
}

#[test]
fn mail_parameters_are_read() {
    let line = "MAIL FROM:<Sender@Example.COM> SIZE=1234 BODY=8BITMIME SMTPUTF8 AUTH=<> ENVID=QQ314159 RET=HDRS";
    let Ok(Command::Mail { sender, parameters }) = parse(line) else {
        panic!("a valid command");
    };
    assert_eq!((sender.local_part(), sender.domain()), ("Sender", "example.com"));
    let expected = MailParameters {
        size: Some(1234),
        body_type: BodyType::EightBitMime,
        smtp_utf8: true,
        auth: Some("<>".to_owned()),
        envelope_id: Some("QQ314159".to_owned()),
        returns_headers_only: true,
    };
    assert_eq!(parameters, expected);
    assert_eq!(mail_parameters("MAIL FROM:<a@b.c>"), MailParameters::default());
    assert_eq!(mail_parameters("mail from: <a@b.c>  body=binarymime ").body_type, BodyType::BinaryMime);
    assert_eq!(mail_parameters("MAIL FROM:<a@b.c> BODY=7bit RET=full"), MailParameters::default());
}

#[test]
fn rcpt_parameters_are_read() {
    let command = parse("RCPT TO:<a@b.example> NOTIFY=SUCCESS,FAILURE ORCPT=rfc822;x@y.example");
    let parameters = RcptParameters {
        notify: Some("SUCCESS,FAILURE".to_owned()),
        original_recipient: Some("rfc822;x@y.example".to_owned()),
    };
    assert_eq!(command, Ok(Command::Rcpt { recipient: email("a@b.example"), parameters }));
}

#[test]
fn an_empty_path_is_only_a_sender() {
    let null_sender = Command::Mail { sender: EmailAddress::null(), parameters: MailParameters::default() };
    assert_eq!(parse("MAIL FROM:<>"), Ok(null_sender));
    assert_eq!(parse("RCPT TO:<>"), Err(CommandError::Syntax));
}

#[test]
fn unusual_paths_are_read() {
    let cases = [
        ("RCPT TO:<@relay1.example,@relay2.example:user@dest.example>", "user@dest.example"),
        ("RCPT TO:<\"a>b\"@example.com>", "\"a>b\"@example.com"),
        ("RCPT TO:<\"a\\\">b\"@example.com>", "\"a\\\">b\"@example.com"),
        ("RCPT TO:<user@[192.0.2.1]>", "user@[192.0.2.1]"),
    ];
    for (line, expected) in cases {
        assert_eq!(recipient(line).as_str(), expected);
    }
}

#[test]
fn bad_mail_and_rcpt_commands_are_refused() {
    use CommandError::{BadParameter, ParameterNotImplemented, Syntax};
    let long_envelope_id = format!("MAIL FROM:<a@b.c> ENVID={}", "x".repeat(101));
    let cases = [
        ("MAIL", Syntax),
        ("MAIL TO:<a@b.c>", Syntax),
        ("MAIL FROM:user@example.com", Syntax),
        ("MAIL FROM:<user@example.com", Syntax),
        ("MAIL FROM:<\"user@example.com>", Syntax),
        ("MAIL FROM:<a@b.c>junk", Syntax),
        ("MAIL FROM:<@relay.example>", Syntax),
        ("MAIL FROM:<a@b.c> SIZE=abc", BadParameter),
        ("MAIL FROM:<a@b.c> SIZE=", BadParameter),
        ("MAIL FROM:<a@b.c> SIZE=-1", BadParameter),
        ("MAIL FROM:<a@b.c> SIZE=+1", BadParameter),
        ("MAIL FROM:<a@b.c> SIZE=99999999999999999999", BadParameter),
        ("MAIL FROM:<a@b.c> SIZE", BadParameter),
        ("MAIL FROM:<a@b.c> SIZE=1 size=2", BadParameter),
        ("MAIL FROM:<a@b.c> BODY=WHATEVER", BadParameter),
        ("MAIL FROM:<a@b.c> SMTPUTF8=1", BadParameter),
        ("MAIL FROM:<a@b.c> RET=SOME", BadParameter),
        ("MAIL FROM:<a@b.c> ENVID=é", BadParameter),
        (long_envelope_id.as_str(), BadParameter),
        ("MAIL FROM:<üser@b.c>", BadParameter),
        ("MAIL FROM:<a@b.c> FOO=1", ParameterNotImplemented),
        ("RCPT TO:<a@b.c> NOTIFY", BadParameter),
        ("RCPT TO:<a@b.c> FOO=1", ParameterNotImplemented),
        ("RCPT FROM:<a@b.c>", Syntax),
    ];
    for (line, error) in cases {
        assert_eq!(parse(line), Err(error), "{line:?}");
    }
}

#[test]
fn an_international_sender_needs_the_smtputf8_parameter() {
    let Ok(Command::Mail { sender, .. }) = parse("MAIL FROM:<üser@bücher.example> SMTPUTF8") else {
        panic!("a valid command");
    };
    assert!(sender.is_international());
    let without_utf8 = CommandOptions { allows_smtp_utf8: false, ..CommandOptions::default() };
    let line = "MAIL FROM:<a@b.c> SMTPUTF8";
    assert_eq!(Command::parse(line.as_bytes(), &without_utf8), Err(CommandError::BadParameter));
}

#[test]
fn a_path_that_is_not_utf8_is_refused() {
    let command = Command::parse(b"RCPT TO:<\xFFuser@example.com>", &CommandOptions::default());
    assert_eq!(command, Err(CommandError::Syntax));
}

#[test]
fn chunks_are_read() {
    for (line, size, is_last) in [
        ("BDAT 100", 100, false),
        ("BDAT 0 LAST", 0, true),
        ("bdat 5  last ", 5, true),
        ("BDAT 999999999999", 999_999_999_999, false),
    ] {
        assert_eq!(parse(line), Ok(Command::Bdat(Chunk { size, is_last })));
    }

    for line in ["BDAT", "BDAT -1", "BDAT +1", "BDAT 5 MORE", "BDAT LAST", "BDAT 1234567890123", "BDAT 5 LAST x"] {
        assert_eq!(parse(line), Err(CommandError::Syntax), "{line:?}");
    }
}

#[test]
fn an_auth_command_may_carry_the_first_response() {
    let auth = |mechanism: &str, response: Option<&str>| Command::Auth {
        mechanism: mechanism.to_owned(),
        initial_response: response.map(str::to_owned),
    };
    assert_eq!(parse("AUTH plain AGZvbwBiYXI="), Ok(auth("PLAIN", Some("AGZvbwBiYXI="))));
    assert_eq!(parse("AUTH LOGIN"), Ok(auth("LOGIN", None)));
    assert_eq!(parse("AUTH SCRAM-SHA-256 ="), Ok(auth("SCRAM-SHA-256", Some("="))));
    for line in ["AUTH", "AUTH PLAIN a b", "AUTH PL/AIN", "AUTH PLAIN é"] {
        assert_eq!(parse(line), Err(CommandError::Syntax), "{line:?}");
    }
}

#[test]
fn unknown_words_control_characters_and_long_lines_are_refused() {
    for line in ["FROB it", "", " ", "MAI", "MAILFROM:<a@b.c>", "STARTTLSX"] {
        assert_eq!(parse(line), Err(CommandError::UnknownCommand), "{line:?}");
    }

    for line in ["NOOP\0", "NOOP\u{1}", "NOOP \u{7f}", "MAIL FROM:<a@b.c>\r"] {
        assert_eq!(parse(line), Err(CommandError::InvalidCharacter), "{line:?}");
    }

    let line_of = |length: usize| format!("NOOP {}", "a".repeat(length - 5));
    assert_eq!(parse(&line_of(2046)), Ok(Command::Noop));
    assert_eq!(parse(&line_of(2047)), Err(CommandError::LineTooLong));
}

#[test]
fn every_refusal_has_a_permanent_reply() {
    for error in [
        CommandError::UnknownCommand,
        CommandError::Syntax,
        CommandError::BadParameter,
        CommandError::ParameterNotImplemented,
        CommandError::LineTooLong,
        CommandError::InvalidCharacter,
    ] {
        assert!(error.reply().is_permanent_failure());
    }
}

#[test]
fn random_lines_are_read_or_refused() {
    const STARTS: &[&str] = &["", "MAIL FROM:<a@b.c> ", "MAIL FROM:<", "RCPT TO:<", "EHLO ", "BDAT ", "AUTH "];
    let mut random = Random::new(9001);
    let mut accepted_count = 0;
    for _ in 0..40_000 {
        let start = *random.pick(STARTS);
        let line = match random.below(3) {
            0 => {
                let length = random.below(200);
                [start.as_bytes(), random.bytes(length).as_slice()].concat()
            }
            1 => format!("{start}{}", random.any_text(60)).into_bytes(),
            _ => {
                let length = random.below(30);
                format!("{start}{}", random.text("a1<>@:.=\" \\SIZEBODY", length)).into_bytes()
            }
        };
        if let Ok(command) = Command::parse(&line, &CommandOptions::default()) {
            accepted_count += 1;
            if let Command::Ehlo { client_name } = &command {
                assert!(!client_name.contains(['\r', '\n', '\0']));
            }

            assert!(line.len() >= 4 || command.verb() == Verb::Noop);
        }
    }

    assert!(accepted_count > 500, "only {accepted_count} lines were accepted");
}
