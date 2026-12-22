use eggmail_testkit::RawSmtpClient;

use crate::support::{TestServer, count};

async fn assert_refused_and_closed(server: &TestServer, client: &mut RawSmtpClient, context: &str) {
    let reply = client.read_reply().await.unwrap_or_else(|| panic!("no reply to {context:?}"));
    assert_eq!(reply.code(), 500, "{context:?}");
    client.expect_close().await;
    assert!(server.records.messages().is_empty(), "{context:?}");
    assert_eq!(count(&server.records.sender_checks), 1, "{context:?}");
}

#[tokio::test]
async fn a_forged_end_of_data_closes_the_connection_and_delivers_nothing() {
    for payload in [
        "Subject: x\r\n\r\nbo\0dy\r\n.\r\n",
        "Subject: x\r\n\r\nbo\rdy\r\n.\r\n",
        "Subject: x\r\n\r\nbody\nmore\r\n.\r\n",
        "\n.\nMAIL FROM:<evil@example.org>\r\n",
        "\r.\rMAIL FROM:<evil@example.org>\r\n",
        "Subject: x\r\n\r\nbody\r\n.\n",
        "Subject: x\r\n\r\nbody\r\n\r.\r\n",
        "Subject: x\r\n\r\nbody\r.\r\nMAIL FROM:<evil@example.org>\r\n",
        "Subject: x\r\n\r\nbody\n.\r\nRCPT TO:<evil@example.org>\r\nDATA\r\nsmuggled\r\n.\r\n",
        "Subject: x\r\n\r\nbody\r\n.\r\r\nMAIL FROM:<evil@example.org>\r\n",
        "Subject: x\r\n\r\nbody\r\n\0.\r\n",
    ] {
        let server = TestServer::start();
        let mut client = server.greeted("open").await;
        client.begin_data().await;
        client.send(payload).await;
        assert_refused_and_closed(&server, &mut client, payload).await;
        assert_eq!(server.records.refusals(), [500]);
    }
}

#[tokio::test]
async fn a_forged_end_of_data_is_found_when_it_is_split() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    for piece in ["Subject: x\r\n\r\nbody\r", "\r", ".", "\r", "\r\nMAIL FROM:<evil@example.org>\r\n"] {
        if client.try_send(piece.as_bytes()).await.is_err() {
            break;
        }
    }

    assert_refused_and_closed(&server, &mut client, "a split terminator").await;
}

#[tokio::test]
async fn a_message_sent_byte_by_byte_arrives_once_and_unchanged() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    for byte in b"Subject: split\r\n\r\nline one\r\n.dotted\r\n..two dots\r\n\r\n.\r\n" {
        client.try_send(&[*byte]).await.expect("the server reads");
    }

    client.expect(250).await;
    assert_eq!(server.records.bodies(), ["Subject: split\r\n\r\nline one\r\ndotted\r\n.two dots\r\n\r\n"]);
}

#[tokio::test]
async fn commands_after_the_real_end_of_data_start_a_new_message() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    client
        .send(
            "Subject: one\r\n\r\nfirst\r\n.\r\nMAIL FROM:<second@b.example>\r\nRCPT TO:<c@d.example>\r\nDATA\r\n\
             Subject: two\r\n\r\nsecond\r\n.\r\n",
        )
        .await;
    client.expect_each(&[250, 250, 250, 354, 250]).await;
    assert_eq!(server.records.bodies(), ["Subject: one\r\n\r\nfirst\r\n", "Subject: two\r\n\r\nsecond\r\n"]);
    assert_eq!(server.records.messages()[1].sender, "second@b.example");
}

#[tokio::test]
async fn chunks_follow_the_same_line_ending_rule() {
    for body in [
        "Subject: x\n\nbody\r\n",
        "Subject: x\r\n\r\nbody\n.\n",
        "Subject: x\r\n\r\nbo\0dy\r\n",
        "Subject: x\r\n\r\nbo\rdy\r\n",
        "Subject: x\r\n\r\nbody\r",
        "\n.\n",
    ] {
        let server = TestServer::start();
        let mut client = server.greeted("open").await;
        client.begin_message("a@b.example", &["c@d.example"]).await;
        client.send(&format!("BDAT {} LAST\r\n{body}", body.len())).await;
        assert_refused_and_closed(&server, &mut client, body).await;
    }
}

#[tokio::test]
async fn a_line_ending_may_be_split_across_chunks_but_not_left_incomplete() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_message("a@b.example", &["c@d.example"]).await;
    client.send("BDAT 11\r\nSubject: x\r").await;
    client.expect(250).await;
    client.send("BDAT 6\r\n\nbody\n").await;
    assert_refused_and_closed(&server, &mut client, "a bare line feed in the second chunk").await;
}

#[tokio::test]
async fn a_command_with_control_characters_or_a_bare_line_ending_never_runs() {
    for line in [
        "NOOP\0\r\n",
        "MAIL FROM:<a@b.example>\0\r\n",
        "EHLO a\u{1}b\r\n",
        "RCPT TO:<c@d.example>\n",
        "RSET\r",
    ] {
        let server = TestServer::start();
        let mut client = server.greeted("open").await;
        client.send(&format!("{line}QUIT\r\n")).await;
        assert!(client.read_reply().await.is_some_and(|reply| reply.is_permanent_failure()), "{line:?}");
        assert_eq!(count(&server.records.sender_checks) + count(&server.records.recipient_checks), 0);
    }
}
