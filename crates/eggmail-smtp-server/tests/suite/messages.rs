use eggmail_smtp_protocol::{BodyType, Reply};
use eggmail_smtp_server::ListenerOptions;

use crate::support::{Behaviour, TestServer, count, eventually};

#[tokio::test]
async fn a_message_arrives_as_it_was_sent() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.command("MAIL FROM:<sender@example.org> SIZE=100 BODY=8BITMIME", 250).await;
    client.command("RCPT TO:<rcpt@example.com>", 250).await;
    client.command("DATA", 354).await;
    client.send("Subject: hi\r\n\r\n..leading dot\r\nline two\r\n.\r\n").await;
    assert!(client.expect(250).await.lines().eq(["Queued as TEST"]));
    let message = server.records.only_message();
    assert_eq!(message.sender, "sender@example.org");
    assert_eq!(message.recipients, ["rcpt@example.com"]);
    assert_eq!(message.body, "Subject: hi\r\n\r\n.leading dot\r\nline two\r\n");
    assert_eq!(message.parameters.body_type, BodyType::EightBitMime);
    assert_eq!((message.user, message.is_encrypted), (None, false));
}

#[tokio::test]
async fn small_and_large_messages_arrive_complete_in_one_session() {
    let lines: String = (0..3000).map(|number| format!("line {number} {}\r\n", "x".repeat(40))).collect();
    let bodies = [
        format!("Subject: small\r\n\r\n{}\r\n", "s".repeat(500)),
        format!("Subject: large\r\n\r\n{lines}"),
        "Subject: small again\r\n\r\nx\r\n".to_owned(),
        String::new(),
    ];
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    for body in &bodies {
        assert_eq!(client.send_message(body).await.code(), 250);
        assert_eq!(server.server.memory().used(), 0);
    }

    assert_eq!(server.records.bodies(), bodies);
}

#[tokio::test]
async fn each_message_has_its_own_envelope() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    for (sender, recipients) in [
        ("Sender.One@example.org", vec!["Rcpt@Example.COM"]),
        ("Sender.One@EXAMPLE.org", vec!["rcpt@example.com", "\"quoted local\"@example.com"]),
        ("two@example.org", vec!["@relay.example,@relay2.example:a@example.com"]),
    ] {
        client.begin_message(sender, &recipients).await;
        client.command("DATA", 354).await;
        client.send("S: x\r\n\r\nb\r\n.\r\n").await;
        client.expect(250).await;
    }

    let envelopes: Vec<_> =
        server.records.messages().into_iter().map(|message| (message.sender, message.recipients)).collect();
    let expected = [
        ("Sender.One@example.org", vec!["Rcpt@example.com"]),
        ("Sender.One@example.org", vec!["rcpt@example.com", "\"quoted local\"@example.com"]),
        ("two@example.org", vec!["a@example.com"]),
    ];
    assert_eq!(envelopes.len(), expected.len());
    for ((sender, recipients), (expected_sender, expected_recipients)) in envelopes.iter().zip(expected) {
        assert_eq!((sender.as_str(), recipients.len()), (expected_sender, expected_recipients.len()));
        assert!(recipients.iter().eq(expected_recipients.iter()));
    }
}

#[tokio::test]
async fn overlong_paths_are_refused_without_harm() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.command(&format!("MAIL FROM:<{}@example.com>", "a".repeat(600)), 501).await;
    client.command(&format!("MAIL FROM:<{}@example.com>", "é".repeat(200)), 501).await;
    client.command("MAIL FROM:<sender@example.org>", 250).await;
}

#[tokio::test]
async fn a_message_over_the_size_limit_is_refused_and_the_session_goes_on() {
    let server = TestServer::with_options(|options| options.max_message_size = 1000);
    let mut client = server.greeted("open").await;
    client.command("MAIL FROM:<a@b.example> SIZE=5000", 552).await;
    for _ in 0..3 {
        let reply = client.send_message(&format!("{}\r\n", "x".repeat(98)).repeat(30)).await;
        assert_eq!((reply.code(), reply.enhanced_code()), (552, Some("5.3.4")));
        assert_eq!(server.server.memory().used(), 0);
    }

    assert_eq!(client.send_message("Subject: ok\r\n\r\nsmall\r\n").await.code(), 250);
    assert_eq!(server.records.bodies(), ["Subject: ok\r\n\r\nsmall\r\n"]);
    assert_eq!(server.records.refusals(), [552, 552, 552]);
}

#[tokio::test]
async fn a_body_type_that_is_not_offered_is_refused() {
    let server = TestServer::with_options(|options| options.offers_eight_bit_mime = false);
    let mut client = server.greeted("open").await;
    client.command("MAIL FROM:<a@b.example> BODY=8BITMIME", 555).await;
    client.command("MAIL FROM:<a@b.example> BODY=BINARYMIME", 555).await;
    client.command("MAIL FROM:<a@b.example> BODY=7BIT", 250).await;
}

#[tokio::test]
async fn a_listener_limit_replaces_the_limit_of_the_server() {
    let server = TestServer::with_options(|options| {
        options.max_message_size = 1_000_000;
        let open = options.listeners[0].clone();
        options.listeners[0] =
            ListenerOptions { max_message_size: Some(2000), max_recipients: Some(2), ..open.clone() };
        options.listeners.push(ListenerOptions { name: "other".to_owned(), ..open });
    });
    let mut other = server.connect("other").await;
    other.expect(220).await;
    assert_eq!(other.ehlo().await.max_message_size, Some(1_000_000));

    let mut client = server.connect("open").await;
    client.expect(220).await;
    assert_eq!(client.ehlo().await.max_message_size, Some(2000));
    client.command("MAIL FROM:<a@sender.test> SIZE=5000", 552).await;
    assert_eq!(client.send_message(&format!("S: x\r\n\r\n{}\r\n", "x".repeat(3000))).await.code(), 552);
    client.begin_message("a@sender.test", &["a@example.org", "b@example.org"]).await;
    let refusal = client.command("RCPT TO:<c@example.org>", 452).await;
    assert_eq!(refusal.enhanced_code(), Some("4.5.3"));
    assert!(server.records.messages().is_empty());
}

#[tokio::test]
async fn a_limit_set_by_the_handler_holds_for_one_transaction() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    let body = format!("Subject: s\r\n\r\n{}\r\n.\r\n", "x".repeat(500));
    for (recipient, code) in [("small@example.org", 552), ("big@example.org", 250)] {
        client.begin_message("a@sender.test", &[recipient]).await;
        client.command("DATA", 354).await;
        client.send(&body).await;
        client.expect(code).await;
    }

    assert_eq!(server.records.refusals(), [552]);
}

#[tokio::test]
async fn the_handler_can_refuse_a_message_before_it_is_sent() {
    let refusal = Reply::new(451, Some("4.7.0"), "Server busy");
    let server = TestServer::with_behaviour(Behaviour { start_refusal: Some(refusal), ..Behaviour::default() });
    let mut client = server.greeted("open").await;
    client.begin_message("a@sender.test", &["b@example.org"]).await;
    assert_eq!(client.command("DATA", 451).await.enhanced_code(), Some("4.7.0"));
    client.command("DATA", 503).await;
    client.command("MAIL FROM:<a@sender.test>", 250).await;
    assert_eq!(count(&server.records.message_starts), 1);
    assert!(server.records.refusals().is_empty());
}

#[tokio::test]
async fn the_reply_of_the_handler_ends_the_transaction() {
    let reply = Reply::new(451, Some("4.3.0"), "try later");
    let server = TestServer::with_behaviour(Behaviour { final_reply: Some(reply), ..Behaviour::default() });
    let mut client = server.greeted("open").await;
    assert_eq!(client.send_message("S: x\r\n\r\nb\r\n").await.code(), 451);
    client.command("MAIL FROM:<a@b.example>", 250).await;
}

#[tokio::test]
async fn a_handler_that_fails_ends_only_its_own_session() {
    let server = TestServer::with_behaviour(Behaviour { panics_on_message: true, ..Behaviour::default() });
    let mut unaffected = server.greeted("open").await;
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    client.send("S: x\r\n\r\nb\r\n.\r\n").await;
    client.expect_close().await;
    unaffected.command("NOOP", 250).await;
    server.greeted("open").await;
    let server = &server.server;
    eventually("the memory is given back", || server.memory().used() == 0).await;
}

#[tokio::test]
async fn a_client_that_leaves_in_the_middle_of_a_message_leaves_nothing_behind() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    client.send("Subject: half\r\n\r\nno end of data").await;
    drop(client);
    eventually("the refusal is reported", || server.records.refusals().len() == 1).await;
    eventually("the memory is given back", || server.server.memory().used() == 0).await;
    let mut again = server.greeted("open").await;
    assert_eq!(again.send_message("Subject: after\r\n\r\nfine\r\n").await.code(), 250);
    assert_eq!(server.records.bodies(), ["Subject: after\r\n\r\nfine\r\n"]);
}
