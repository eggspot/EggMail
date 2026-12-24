use std::time::Duration;

use eggmail_testkit::{Random, RawImapClient};

use crate::support::{PASSWORD, TestServer, USER, letter};

const FRAGMENTS: [&str; 24] = [
    "a1 NOOP\r\n",
    "a2 SELECT INBOX\r\n",
    "a3 FETCH 1:* (FLAGS BODY[]<1.7>)\r\n",
    "a4 UID FETCH 1:* BODYSTRUCTURE\r\n",
    "a5 SEARCH OR SEEN (NOT TEXT x)\r\n",
    "a6 STORE 1 FLAGS (\\Deleted x)\r\n",
    "a7 EXPUNGE\r\n",
    "a8 APPEND INBOX {5+}\r\na: b\r\n",
    "a9 IDLE\r\n",
    "DONE\r\n",
    "b1 COPY 1:3 Sent\r\n",
    "b2 LIST (SUBSCRIBED) \"\" (% *) RETURN (STATUS (UNSEEN))\r\n",
    "b3 SELECT INBOX (QRESYNC (700 3 1:9))\r\n",
    "b4 ENABLE QRESYNC\r\n",
    "b5 LOGIN {3}\r\n",
    "(",
    ")",
    "\"",
    "{9+}\r\n",
    "{4294967295}\r\n",
    "\r\n",
    "\0",
    " ",
    "\\",
];

fn random_input(random: &mut Random) -> Vec<u8> {
    let mut input = Vec::new();
    for _ in 0..random.in_range(1..12) {
        if random.chance(5) {
            let length = random.in_range(1..64);
            input.extend(random.bytes(length));
        } else {
            input.extend_from_slice(random.pick(&FRAGMENTS).as_bytes());
        }
    }

    input
}

#[tokio::test]
async fn random_input_never_harms_the_server() {
    let server = TestServer::with_options(|options| {
        options.sign_in_timeout = Duration::from_secs(2);
        options.inactivity_timeout = Duration::from_secs(2);
        options.max_connections_per_network = 1000;
    });
    server.mailbox.add("INBOX", &letter("one"));
    let mut random = Random::new(2026);
    for _ in 0..150 {
        let mut client = if random.chance(4) {
            server.connect().await
        } else {
            RawImapClient::signed_in(server.address(), USER, PASSWORD).await
        };
        let _ = client.try_send(&random_input(&mut random)).await;
        if random.chance(2) {
            client.stop_sending().await;
            client.expect_close().await;
        }
    }

    let mut client = server.opened("INBOX").await;
    client.ok("FETCH 1:* (FLAGS ENVELOPE)").await;
}
