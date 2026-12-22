use eggmail_smtp_protocol::{Reply, replies};

fn shown(reply: &Reply, includes_enhanced_code: bool) -> String {
    let mut output = Vec::new();
    reply.append_to(&mut output, includes_enhanced_code);
    String::from_utf8(output).expect("a UTF-8 reply")
}

#[test]
fn a_reply_is_written_with_or_without_the_enhanced_code() {
    assert_eq!(shown(&replies::SENDER_OK, true), "250 2.1.0 Sender OK\r\n");
    assert_eq!(shown(&replies::SENDER_OK, false), "250 Sender OK\r\n");
    assert_eq!(shown(&replies::START_DATA, true), "354 End data with <CR><LF>.<CR><LF>\r\n");
    assert_eq!(shown(&Reply::new(250, None, "café"), true), "250 café\r\n");
}

#[test]
fn every_line_but_the_last_has_a_hyphen() {
    let lines = ["mail.example.com", "PIPELINING", "8BITMIME"].map(str::to_owned).to_vec();
    let reply = Reply::with_lines(250, None, lines.clone());
    assert_eq!(shown(&reply, true), "250-mail.example.com\r\n250-PIPELINING\r\n250 8BITMIME\r\n");
    assert!(reply.lines().eq(lines.iter().map(String::as_str)));
    assert_eq!(reply.to_string(), "250 mail.example.com | PIPELINING | 8BITMIME");
    let denied = Reply::with_lines(550, Some("5.7.1"), vec!["No".to_owned(), "Really".to_owned()]);
    assert_eq!(shown(&denied, true), "550-5.7.1 No\r\n550 5.7.1 Really\r\n");
}

#[test]
fn equal_replies_are_equal_however_they_were_made() {
    let made = Reply::new(250, Some("2.0.0"), "OK".to_owned());
    assert_eq!(made, replies::OK);
    assert_eq!(Reply::with_lines(250, Some("2.0.0"), vec!["OK".to_owned()]), replies::OK);
    assert_eq!(made.to_string(), "250 2.0.0 OK");
}

#[test]
fn text_with_line_breaks_cannot_start_another_reply() {
    let expected = "250 ok  550 evil \r\n";
    assert_eq!(shown(&Reply::new(250, None, "ok\r\n550 evil\0"), true), expected);
    assert_eq!(shown(&Reply::with_lines(250, None, vec!["ok\r\n550 evil\0".to_owned()]), true), expected);
}

#[test]
fn the_class_of_a_reply_comes_from_its_code() {
    for (code, class) in [(220, 2), (250, 2), (354, 3), (421, 4), (451, 4), (500, 5), (599, 5)] {
        let reply = Reply::new(code, None, "x");
        let classes = [
            reply.is_positive_completion(),
            reply.is_intermediate(),
            reply.is_transient_failure(),
            reply.is_permanent_failure(),
        ];
        assert_eq!(classes, [2, 3, 4, 5].map(|expected| expected == class), "{code}");
    }
}

#[test]
#[should_panic(expected = "between 200 and 599")]
fn a_code_outside_the_smtp_range_is_a_programming_error() {
    let _ = Reply::new(100, None, "x");
}

#[test]
fn the_greeting_names_the_host_and_the_product() {
    assert_eq!(shown(&replies::greeting("mx.example.com", "EggMail"), true), "220 mx.example.com ESMTP EggMail\r\n");
}
