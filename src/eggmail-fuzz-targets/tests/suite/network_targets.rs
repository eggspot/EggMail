use eggmail_fuzz_targets::{Ending, converse, transcript};
use eggmail_smtp_client::ClientErrorKind;

const WILLING_SERVER: &str = "\x00220 mx.example.net ESMTP\r\n250-mx.example.net\r\n250-PIPELINING\r\n250 8BITMIME\r\n\
    250 2.1.0 OK\r\n250 2.1.5 OK\r\n550 5.1.1 No such user\r\n354 Go ahead\r\n250 2.0.0 Queued as 1\r\n\
    221 2.0.0 Bye\r\n";

fn answers_to(commands: &str) -> String {
    String::from_utf8(transcript(commands.as_bytes())).expect("replies in UTF-8")
}

#[test]
fn the_session_target_really_talks_to_the_server() {
    let answers = answers_to(
        "\0EHLO fuzz.example\r\nMAIL FROM:<a@example.com>\r\nRCPT TO:<b@example.net>\r\nDATA\r\n\
         Subject: x\r\n\r\n..dot\r\n.\r\nQUIT\r\n",
    );

    assert!(answers.starts_with("220 "), "{answers}");
    assert!(answers.contains("250 2.0.0 Queued"), "{answers}");
    assert!(answers.contains("221 "), "{answers}");
}

#[test]
fn a_smuggled_message_is_not_accepted() {
    let answers = answers_to(
        "\0EHLO x\r\nMAIL FROM:<a@b.example>\r\nRCPT TO:<c@d.example>\r\nDATA\r\nx\r\n.\n\r\n\
         MAIL FROM:<smuggled@x.example>\r\n",
    );

    assert!(answers.contains("354 "), "{answers}");
    assert!(!answers.contains("250 2.0.0 Queued"), "{answers}");
}

#[test]
fn an_odd_first_byte_talks_to_the_submission_listener() {
    let answers = answers_to("\u{1}EHLO x\r\nMAIL FROM:<a@b.example>\r\n");

    assert!(answers.contains("STARTTLS"), "{answers}");
    assert!(answers.contains("530 "), "{answers}");
}

#[test]
fn the_client_target_really_drives_the_client() {
    let conversation = converse(WILLING_SERVER.as_bytes());
    let sent = String::from_utf8(conversation.sent).expect("commands in UTF-8");

    assert!(matches!(conversation.ending, Ending::Delivered), "{:?}", conversation.ending);
    assert!(sent.contains("EHLO client.example.com\r\n"), "{sent}");
    assert!(sent.contains("RCPT TO:<c@example.net>"), "{sent}");
    assert!(sent.contains("\r\n..leading dot\r\n.\r\n"), "{sent}");
}

#[test]
fn a_server_that_refuses_the_client_is_an_ordinary_error() {
    let conversation = converse(b"\x00554 5.7.1 Go away\r\n");

    assert!(
        matches!(&conversation.ending, Ending::GaveUp(ClientErrorKind::Refused(reply)) if reply.code() == 554),
        "{:?}",
        conversation.ending
    );
}
