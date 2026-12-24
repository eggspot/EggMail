use std::time::Duration;

use eggmail_testkit::RawImapClient;

use crate::support::{TestServer, letter};

#[tokio::test]
async fn a_message_above_the_limit_is_refused_before_it_is_sent() {
    let server = TestServer::with_options(|options| options.max_message_size = 1000);
    let mut client = server.signed_in().await;
    client.refused("APPEND INBOX {1001}", "NO [TOOBIG]").await;
    client.ok("NOOP").await;
    let too_large = client.append("INBOX", "", &"x".repeat(200_000)).await;
    assert!(too_large.status.starts_with("NO [TOOBIG]"), "{too_large:?}");
    let accepted = client.append("INBOX", "", &letter("small")).await;
    assert!(accepted.is_ok(), "{accepted:?}");
    assert_eq!(server.mailbox.contents_of("INBOX"), [letter("small")]);
}

#[tokio::test]
async fn literals_outside_append_stay_small() {
    let server = TestServer::start();
    let mut client = server.connect().await;
    client.refused("LOGIN {1025}", "NO [TOOBIG]").await;
    client.refused(&format!("LOGIN {{2000+}}\r\n{} {{3+}}\r\nabc", "x".repeat(2000)), "NO [TOOBIG]").await;
    client.ok("NOOP").await;
    let mut client = server.signed_in().await;
    client.refused("CREATE {65537}", "NO [TOOBIG]").await;
    client.ok("NOOP").await;
}

#[tokio::test]
async fn an_endless_command_ends_the_connection() {
    let server = TestServer::start();
    let mut client = server.connect().await;
    let _ = client.try_send(&vec![b'x'; 30_000]).await;
    assert_eq!(client.line().await, "* BYE The command is too long");
    let mut client = server.signed_in().await;
    let _ = client.try_send(&vec![b'x'; 100_000]).await;
    assert_eq!(client.line().await, "* BYE The command is too long");
}

#[tokio::test]
async fn too_many_bad_commands_end_the_connection() {
    let server = TestServer::start();
    for mut client in [server.connect().await, server.signed_in().await] {
        for _ in 0..20 {
            client.refused("NONSENSE", "BAD").await;
        }

        assert_eq!(client.line().await, "* BYE Too many bad commands");
        client.expect_close().await;
    }
}

#[tokio::test]
async fn lists_that_multiply_the_answer_are_limited() {
    let server = TestServer::start();
    let mut client = server.opened("INBOX").await;
    for (command, item, most) in [
        ("FETCH 1:* (", "BODY.PEEK[HEADER]", 100),
        ("LIST \"\" (", "*", 20),
        ("STATUS INBOX (", "MESSAGES", 20),
        ("LIST \"\" * RETURN (STATUS (", "MESSAGES", 20),
    ] {
        let end = ")".repeat(command.matches('(').count());
        let asked = |count: usize| format!("{command}{}{end}", vec![item; count].join(" "));
        client.ok(&asked(most)).await;
        client.refused(&asked(most + 1), "BAD").await;
    }
}

#[tokio::test]
async fn connections_are_limited_per_network() {
    let server = TestServer::with_options(|options| options.max_connections_per_network = 2);
    let one = server.signed_in().await;
    let _two = server.signed_in().await;
    assert_eq!(server.server.open_connections(), 2);
    assert!(RawImapClient::try_connect(server.address()).await.is_err());
    drop(one);
    for _ in 0..1000 {
        if server.server.open_connections() < 2 {
            break;
        }

        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    server.signed_in().await;
}

#[tokio::test]
async fn memory_is_given_back_after_use() {
    let server = TestServer::with_options(|options| {
        options.max_memory = 1000;
        options.max_memory_per_network = 1000;
    });
    server.mailbox.add("INBOX", &letter("one"));
    let mut client = server.opened("INBOX").await;
    client.ok("FETCH 1 BODY.PEEK[]<0.5>").await;
    assert_eq!(server.server.memory().used(), letter("one").len() as u64);
    client.refused("APPEND INBOX {900}", "NO [UNAVAILABLE]").await;
    client.ok("NOOP").await;
    assert_eq!(server.server.memory().used(), 0);
    assert!(client.append("INBOX", "", &"x".repeat(900)).await.is_ok());
    client.ok("NOOP").await;
    assert_eq!(server.server.memory().used(), 0);
}

#[tokio::test]
async fn an_idle_connection_is_closed() {
    let server = TestServer::with_options(|options| options.inactivity_timeout = Duration::from_millis(200));
    let mut client = server.signed_in().await;
    assert_eq!(client.line().await, "* BYE The connection was idle for too long");
    client.expect_close().await;
}
