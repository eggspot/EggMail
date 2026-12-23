use eggmail_imap_server::{FlagSet, SystemFlags};

use crate::support::{TestServer, letter, with_letters};

fn keywords(server: &TestServer) -> Vec<String> {
    server.mailbox.flags_in("INBOX")[0].1.keywords.clone()
}

#[tokio::test]
async fn flags_are_added_removed_and_replaced() {
    let server = with_letters(2);
    let mut client = server.opened("INBOX").await;
    let cases = [
        ("STORE 1 +FLAGS (\\Seen $Junk)", "* 1 FETCH (FLAGS (\\Seen $Junk))"),
        ("STORE 1 +FLAGS \\Flagged", "* 1 FETCH (FLAGS (\\Flagged \\Seen $Junk))"),
        ("STORE 1 -FLAGS (\\Seen)", "* 1 FETCH (FLAGS (\\Flagged $Junk))"),
        ("UID STORE 1 FLAGS (\\Answered Todo)", "* 1 FETCH (UID 1 FLAGS (\\Answered Todo))"),
        ("STORE 1 FLAGS ()", "* 1 FETCH (FLAGS ())"),
        ("STORE 1 -FLAGS (\\Seen)", "* 1 FETCH (FLAGS ())"),
    ];
    for (command, expected) in cases {
        assert_eq!(client.ok(command).await.only(), expected, "{command}");
    }

    assert!(client.ok("STORE 1:2 +FLAGS.SILENT (\\Deleted)").await.untagged.is_empty());
    assert!(client.ok("NOOP").await.untagged.is_empty());
    let deleted = FlagSet { system: SystemFlags::DELETED, keywords: Vec::new() };
    assert_eq!(server.mailbox.flags_in("INBOX"), [(1, deleted.clone()), (2, deleted)]);
}

#[tokio::test]
async fn replacing_flags_treats_each_message_by_what_it_had() {
    let server = with_letters(2);
    let mut client = server.opened("INBOX").await;
    client.ok("STORE 1 +FLAGS (Old Kept)").await;
    client.ok("STORE 1:2 FLAGS (Kept New)").await;
    for (uid, flags) in server.mailbox.flags_in("INBOX") {
        let mut names = flags.keywords;
        names.sort_unstable();
        assert_eq!(names, ["Kept", "New"], "{uid}");
    }
}

#[tokio::test]
async fn a_conditional_change_leaves_messages_changed_meanwhile_alone() {
    let server = with_letters(3);
    let mut client = server.opened("INBOX").await;
    let known = server.mailbox.mod_sequence();
    server.mailbox.flag("INBOX", &[2], SystemFlags::FLAGGED);
    let command = format!("STORE 1:3 (UNCHANGEDSINCE {known}) +FLAGS.SILENT (Done)");
    let answer = client.ok(&command).await;
    assert!(answer.status.starts_with("OK [MODIFIED 2]"), "{answer:?}");
    let changed = answer.lines_with("MODSEQ");
    assert_eq!(changed.len(), 3, "{answer:?}");
    assert_eq!(answer.lines_with("* 2 FETCH (FLAGS (\\Flagged)").len(), 1, "{answer:?}");
    assert_eq!(keywords(&server), ["Done"]);
}

#[tokio::test]
async fn messages_are_copied_with_their_new_uids() {
    let server = with_letters(3);
    server.mailbox.add("Work/2026", &letter("there"));
    let mut client = server.opened("INBOX").await;
    let copied = client.ok("COPY 1,3 Work/2026").await;
    assert!(copied.status.starts_with("OK [COPYUID 700 1,3 2:3]"), "{copied:?}");
    assert_eq!(server.mailbox.contents_of("Work/2026").len(), 3);
    client.refused("COPY 1 Nowhere", "NO [TRYCREATE]").await;
    client.ok("UID COPY 77,78 Sent").await;
    assert!(client.ok("COPY 1 INBOX").await.lines_with("* 4 EXISTS").len() == 1);
}

#[tokio::test]
async fn moved_messages_leave_the_open_folder() {
    let server = with_letters(3);
    let mut client = server.opened("INBOX").await;
    let moved = client.ok("MOVE 1:2 Trash").await;
    assert!(moved.untagged[0].starts_with("* OK [COPYUID 700 1:2 1:2]"), "{moved:?}");
    assert_eq!(moved.untagged[1..], ["* 2 EXPUNGE", "* 1 EXPUNGE"]);
    assert_eq!(client.ok("FETCH 1 UID").await.only(), "* 1 FETCH (UID 3)");
    client.refused("MOVE 1 INBOX", "NO [CANNOT]").await;
    client.refused("MOVE 1 Nowhere", "NO [TRYCREATE]").await;
    client.ok("EXAMINE INBOX").await;
    client.refused("MOVE 1 Trash", "NO [CANNOT]").await;
    assert_eq!(server.mailbox.contents_of("Trash").len(), 2);
}

#[tokio::test]
async fn only_marked_messages_are_expunged() {
    let server = with_letters(4);
    let mut client = server.opened("INBOX").await;
    client.ok("STORE 1,3,4 +FLAGS.SILENT (\\Deleted)").await;
    assert_eq!(client.ok("UID EXPUNGE 2:3").await.untagged, ["* 3 EXPUNGE"]);
    assert_eq!(client.ok("EXPUNGE").await.untagged, ["* 3 EXPUNGE", "* 1 EXPUNGE"]);
    assert!(client.ok("EXPUNGE").await.untagged.is_empty());
    assert_eq!(server.mailbox.contents_of("INBOX"), [letter("m2")]);
}

#[tokio::test]
async fn an_appended_message_is_stored_and_announced() {
    let server = with_letters(1);
    let mut client = server.opened("INBOX").await;
    let message = letter("appended");
    let answer = client.append("INBOX", "(\\Seen Note) \" 7-Feb-1994 21:52:25 -0800\" ", &message).await;
    assert!(answer.status.starts_with("OK [APPENDUID 700 2]"), "{answer:?}");
    assert_eq!(answer.untagged, ["* 2 EXISTS"]);
    let stored = client.ok("FETCH 2 (FLAGS INTERNALDATE)").await;
    let expected = "* 2 FETCH (FLAGS (\\Seen Note) INTERNALDATE \" 8-Feb-1994 05:52:25 +0000\")";
    assert_eq!(stored.only(), expected);
    assert_eq!(server.mailbox.contents_of("INBOX")[1], message);
    let missing = client.append("Nowhere", "", &message).await;
    assert!(missing.status.starts_with("NO [TRYCREATE]"), "{missing:?}");
    server.mailbox.set_quota_limit(Some(10));
    let full = client.append("INBOX", "", &message).await;
    assert!(full.status.starts_with("NO [OVERQUOTA]"), "{full:?}");
}

#[tokio::test]
async fn a_client_may_wait_for_permission_to_send_a_message() {
    let server = TestServer::start();
    let mut client = server.signed_in().await;
    let tag = client.start("APPEND Sent {8}").await;
    assert_eq!(client.line().await, "+ Ready");
    client.send("A: b\r\n\r\n\r\n").await;
    let answer = client.finish(&tag).await;
    assert!(answer.status.starts_with("OK [APPENDUID 700 1]"), "{answer:?}");
    assert!(client.ok("NOOP").await.untagged.is_empty());
}
