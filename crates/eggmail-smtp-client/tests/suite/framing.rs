use eggmail_smtp_client::{ClientOptions, LocalFailure, Outcome};

use crate::support::{Receiver, connect, envelope_to, message, options};

fn every_framing() -> [ClientOptions; 4] {
    [(false, false), (true, false), (true, true), (false, true)].map(|(uses_pipelining, prefers_chunking)| {
        ClientOptions { uses_pipelining, prefers_chunking, chunk_size: 1024, ..options() }
    })
}

#[tokio::test]
async fn a_body_that_looks_like_the_end_of_data_arrives_as_one_unchanged_message() {
    let long_lines = format!("{}\r\n", "x".repeat(97)).repeat(2000);
    let split_at_a_chunk = format!("{}\r\n.\r\nrest\r\n", "x".repeat(976));
    for body in [
        "Line one\r\n.starts with a dot\r\n..two dots\r\nlast line\r\n",
        "first\r\n.\r\nMAIL FROM:<evil@x.test>\r\nRCPT TO:<evil@x.test>\r\nDATA\r\nsmuggled\r\n.\r\nQUIT\r\n",
        ".\r\n",
        "..\r\n",
        "...\r\n.\r\n..\r\n",
        "line\r\n.\r\n",
        "line\r\n.",
        "\r\n.\r\n\r\n.\r\n",
        "BDAT 5\r\nabcde\r\nBDAT 0 LAST\r\n",
        "x\r\n.dot\r\n..dots\r\n.",
        "",
        long_lines.as_str(),
        split_at_a_chunk.as_str(),
    ] {
        for options in every_framing() {
            let receiver = Receiver::start();
            let framing = (options.uses_pipelining, options.prefers_chunking);
            let mut connection = connect(receiver.plain_target(), options).await.expect("a connection");
            let text = message(body);
            let report =
                connection.send(&envelope_to(&["r@dest.example"]), text.as_bytes()).await.expect("a report");
            assert!(report.is_delivered(), "{framing:?}");
            assert!(connection.end_of_data_started() && connection.is_reusable());
            let received = receiver.only_message().body;
            let may_have_final_line_break = !text.ends_with("\r\n");
            let is_unchanged =
                received == text || (may_have_final_line_break && received == format!("{text}\r\n"));
            assert!(is_unchanged, "{framing:?}: {received:?}");
        }
    }
}

#[tokio::test]
async fn a_message_with_a_bare_line_ending_or_nul_is_never_delivered() {
    for body in ["bare\nlf\r\n", "bare\rcr\r\n", "nul\0byte\r\n", "ends with cr\r"] {
        for options in every_framing() {
            let receiver = Receiver::start();
            let is_found_before_sending = options.prefers_chunking;
            let mut connection = connect(receiver.plain_target(), options).await.expect("a connection");
            let report = connection
                .send(&envelope_to(&["r@dest.example"]), message(body).as_bytes())
                .await
                .expect("a report");
            assert_eq!(report.outcome, Outcome::NotSent(LocalFailure::MalformedMessage), "{body:?}");
            assert_eq!(connection.is_reusable(), is_found_before_sending);
            assert!(!connection.end_of_data_started());
            drop(connection);
            assert!(receiver.messages().is_empty());
        }
    }
}

#[tokio::test]
async fn an_empty_message_is_framed_correctly() {
    for options in every_framing() {
        let receiver = Receiver::start();
        let mut connection = connect(receiver.plain_target(), options).await.expect("a connection");
        let report = connection.send(&envelope_to(&["r@dest.example"]), b"").await.expect("a report");
        assert!(report.is_delivered());
        assert!(["", "\r\n"].contains(&receiver.only_message().body.as_str()));
    }
}
