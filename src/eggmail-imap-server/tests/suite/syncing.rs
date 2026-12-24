use eggmail_imap_server::SystemFlags;

use crate::support::{TestServer, letter, with_letters};

#[tokio::test]
async fn changes_of_others_are_told_after_the_next_command() {
    let server = with_letters(3);
    let mut client = server.opened("INBOX").await;
    server.mailbox.remove("INBOX", &[1]);
    server.mailbox.flag("INBOX", &[3], SystemFlags::SEEN);
    server.mailbox.add("INBOX", &letter("new"));
    let told = client.ok("NOOP").await.untagged;
    assert_eq!(told, ["* 1 EXPUNGE", "* 3 EXISTS", "* 2 FETCH (FLAGS (\\Seen))"]);
    assert!(client.ok("NOOP").await.untagged.is_empty());
}

#[tokio::test]
async fn two_clients_see_what_the_other_does() {
    let server = with_letters(2);
    let mut one = server.opened("INBOX").await;
    let mut two = server.opened("INBOX").await;
    one.ok("STORE 2 +FLAGS (\\Flagged)").await;
    assert_eq!(two.ok("NOOP").await.untagged, ["* 2 FETCH (FLAGS (\\Flagged))"]);
    two.ok("MOVE 1 Trash").await;
    assert_eq!(one.ok("NOOP").await.untagged, ["* 1 EXPUNGE"]);
    two.ok("STORE 1 -FLAGS (\\Flagged)").await;
    assert_eq!(one.ok("CHECK").await.untagged, ["* 1 FETCH (FLAGS ())"]);
}

#[tokio::test]
async fn message_numbers_stay_valid_while_a_command_uses_them() {
    let server = with_letters(3);
    let mut client = server.opened("INBOX").await;
    server.mailbox.remove("INBOX", &[1]);
    let answer = client.refused("FETCH 1:3 UID", "NO [EXPUNGEISSUED]").await;
    assert_eq!(answer.untagged, ["* 2 FETCH (UID 2)", "* 3 FETCH (UID 3)"]);
    let answer = client.ok("SEARCH ALL").await;
    assert_eq!(answer.untagged, ["* SEARCH 2 3"]);
    let answer = client.ok("UID FETCH 3 UID").await;
    assert_eq!(answer.untagged, ["* 3 FETCH (UID 3)", "* 1 EXPUNGE"]);
}

#[tokio::test]
async fn removals_the_mailbox_has_forgotten_are_found_by_comparing() {
    let server = with_letters(4);
    let mut client = server.opened("INBOX").await;
    server.mailbox.forget_removals();
    server.mailbox.remove("INBOX", &[2, 4]);
    assert_eq!(client.ok("NOOP").await.untagged, ["* 4 EXPUNGE", "* 2 EXPUNGE"]);
}

#[tokio::test]
async fn a_client_that_enabled_resync_gets_uids_instead_of_numbers() {
    let server = with_letters(5);
    let mut client = server.resyncing("INBOX").await;
    server.mailbox.remove("INBOX", &[1, 2, 4]);
    server.mailbox.flag("INBOX", &[5], SystemFlags::SEEN);
    let sequence = server.mailbox.mod_sequence();
    let expected = ["* VANISHED 1:2,4".to_owned(), format!("* 2 FETCH (UID 5 FLAGS (\\Seen) MODSEQ ({sequence}))")];
    assert_eq!(client.ok("NOOP").await.untagged, expected);
    client.ok("STORE 1 +FLAGS.SILENT (\\Deleted)").await;
    let expunged = client.ok("EXPUNGE").await;
    assert_eq!(expunged.untagged, ["* VANISHED 3"]);
    let code = format!("OK [HIGHESTMODSEQ {}]", server.mailbox.mod_sequence());
    assert!(expunged.status.starts_with(&code), "{expunged:?}");
    assert_eq!(client.ok("SELECT Trash").await.lines_with("[CLOSED]").len(), 1);
}

#[tokio::test]
async fn a_returning_client_catches_up_with_one_command() {
    let server = with_letters(5);
    let known = server.mailbox.mod_sequence();
    server.mailbox.remove("INBOX", &[2, 3]);
    server.mailbox.flag("INBOX", &[4], SystemFlags::ANSWERED);
    server.mailbox.add("INBOX", &letter("new"));
    for remembers in [true, false] {
        if !remembers {
            server.mailbox.forget_removals();
        }

        let mut client = server.signed_in().await;
        client.ok("ENABLE QRESYNC").await;
        let opened = client.ok(&format!("SELECT INBOX (QRESYNC (700 {known}))")).await;
        assert_eq!(opened.lines_with("VANISHED"), ["* VANISHED (EARLIER) 2:3"]);
        let changed = opened.lines_with(" FETCH ");
        assert_eq!(changed.len(), 2, "{opened:?}");
        assert!(changed[0].starts_with("* 2 FETCH (UID 4 FLAGS (\\Answered) MODSEQ ("), "{opened:?}");
        assert!(changed[1].starts_with("* 4 FETCH (UID 6 FLAGS () MODSEQ ("), "{opened:?}");
        let limited = client.ok(&format!("SELECT INBOX (QRESYNC (700 {known} 1:2))")).await;
        assert_eq!(limited.lines_with("VANISHED"), ["* VANISHED (EARLIER) 2"]);
        assert!(limited.lines_with(" FETCH ").is_empty());
        let other_folder = client.ok(&format!("SELECT INBOX (QRESYNC (699 {known}))")).await;
        assert!(other_folder.lines_with("VANISHED").is_empty());
        let vanished = client.ok(&format!("UID FETCH 1:* (FLAGS) (CHANGEDSINCE {known} VANISHED)")).await;
        assert_eq!(vanished.untagged.len(), 3, "{vanished:?}");
        assert_eq!(vanished.untagged[0], "* VANISHED (EARLIER) 2:3");
    }

    let mut client = server.signed_in().await;
    client.refused("SELECT INBOX (QRESYNC (700 1))", "BAD").await;
}

#[tokio::test]
async fn only_changed_messages_are_fetched_when_asked() {
    let server = with_letters(3);
    let mut client = server.opened("INBOX").await;
    let known = server.mailbox.mod_sequence();
    server.mailbox.flag("INBOX", &[2], SystemFlags::SEEN);
    let sequence = server.mailbox.mod_sequence();
    let answer = client.ok(&format!("FETCH 1:* (FLAGS) (CHANGEDSINCE {known})")).await;
    assert_eq!(answer.untagged[0], format!("* 2 FETCH (FLAGS (\\Seen) MODSEQ ({sequence}))"));
    let found = client.ok(&format!("SEARCH MODSEQ {sequence}")).await;
    assert_eq!(found.lines_with("SEARCH"), [format!("* SEARCH 2 (MODSEQ {sequence})")]);
}

#[tokio::test]
async fn a_client_is_sent_away_when_its_open_folder_disappears() {
    let server = TestServer::start();
    let mut client = server.opened("Work/2026").await;
    server.mailbox.remove_folder("Work/2026");
    client.start("NOOP").await;
    assert_eq!(client.line().await, "* BYE The open folder no longer exists");
    client.expect_close().await;
}
