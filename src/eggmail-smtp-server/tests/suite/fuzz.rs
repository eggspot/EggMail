use std::time::Duration;

use eggmail_testkit::Random;

use crate::support::TestServer;

const FRAGMENTS: [&[u8]; 14] = [
    b"EHLO a\r\n",
    b"MAIL FROM:<a@b.c>\r\n",
    b"RCPT TO:<d@e.f>\r\n",
    b"DATA\r\n",
    b"\r\n.\r\n",
    b"BDAT 5\r\n",
    b"BDAT 0 LAST\r\n",
    b"RSET\r\n",
    b"\n",
    b"\r",
    b"\0",
    b"STARTTLS\r\n",
    b"AUTH PLAIN\r\n",
    b"QUIT\r\n",
];

fn random_input(random: &mut Random) -> Vec<u8> {
    let part_count = random.in_range(1..12);
    let mut input = Vec::new();
    for _ in 0..part_count {
        if random.chance(4) {
            let length = random.in_range(1..64);
            input.extend(random.bytes(length));
        } else {
            input.extend_from_slice(random.pick(&FRAGMENTS));
        }
    }

    input
}

#[tokio::test]
async fn random_input_never_harms_the_server() {
    let server = TestServer::with_options(|options| {
        options.command_timeout = Duration::from_secs(2);
        options.greeting_timeout = Duration::from_secs(2);
        options.data_timeout = Duration::from_secs(2);
        options.max_connections_per_network = 1000;
    });
    let mut random = Random::new(2026);
    for _ in 0..300 {
        let listener = *random.pick(&["open", "submission", "smtps"]);
        let mut client = server.connect(listener).await;
        let _ = client.try_send(&random_input(&mut random)).await;
        if random.chance(2) {
            client.stop_sending().await;
            client.expect_close().await;
        }
    }

    let mut client = server.greeted("open").await;
    let accepted_before = server.records.messages().len();
    assert_eq!(client.send_message("S: x\r\n\r\nfine\r\n").await.code(), 250);
    assert_eq!(server.records.messages().len(), accepted_before + 1);
}
