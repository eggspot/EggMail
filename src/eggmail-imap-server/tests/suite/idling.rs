use std::time::Duration;

use eggmail_imap_server::{Access, SystemFlags};
use eggmail_testkit::RawImapClient;

use crate::support::{TestServer, letter};

async fn idle(client: &mut RawImapClient) -> String {
    let tag = client.start("IDLE").await;
    assert!(client.line().await.starts_with("+ "));
    tag
}

#[tokio::test]
async fn a_waiting_client_hears_of_changes_at_once() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", &letter("one"));
    let mut client = server.opened("INBOX").await;
    server.mailbox.add("INBOX", &letter("before"));
    let tag = idle(&mut client).await;
    assert_eq!(client.line().await, "* 2 EXISTS");
    server.mailbox.add("INBOX", &letter("during"));
    assert_eq!(client.line().await, "* 3 EXISTS");
    server.mailbox.flag("INBOX", &[1], SystemFlags::SEEN);
    assert_eq!(client.line().await, "* 1 FETCH (FLAGS (\\Seen))");
    server.mailbox.remove("INBOX", &[2]);
    assert_eq!(client.line().await, "* 2 EXPUNGE");
    client.send("done\r\n").await;
    assert!(client.finish(&tag).await.is_ok());
    client.ok("NOOP").await;
}

#[tokio::test]
async fn waiting_ends_with_done_only() {
    let server = TestServer::start();
    let mut client = server.signed_in().await;
    let tag = idle(&mut client).await;
    client.send("NOOP\r\n").await;
    assert!(client.finish(&tag).await.status.starts_with("BAD"));
}

#[tokio::test]
async fn a_waiting_client_loses_the_connection_with_its_access() {
    let server = TestServer::with_options(|options| options.access_check_interval = Duration::from_millis(50));
    let mut client = server.opened("INBOX").await;
    idle(&mut client).await;
    server.mailbox.set_access(Access::Ended);
    assert_eq!(client.line().await, "* BYE You no longer have access to this mailbox");
    client.expect_close().await;
}

#[tokio::test]
async fn a_waiting_client_is_kept_awake_and_let_go_in_the_end() {
    let server = TestServer::with_options(|options| {
        options.access_check_interval = Duration::from_millis(20);
        options.idle_notice_interval = Duration::from_millis(100);
        options.inactivity_timeout = Duration::from_secs(1);
    });
    let mut client = server.signed_in().await;
    idle(&mut client).await;
    assert_eq!(client.line().await, "* OK Still here");
    let mut last = client.line().await;
    while last == "* OK Still here" {
        last = client.line().await;
    }

    assert_eq!(last, "* BYE The connection was idle for too long");
    client.expect_close().await;
}
