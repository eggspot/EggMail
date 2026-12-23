use eggmail_imap_server::{Access, SystemFlags};

use crate::support::{TestServer, letter};

#[tokio::test]
async fn folders_are_listed_created_renamed_and_deleted() {
    let server = TestServer::start();
    let mut client = server.signed_in().await;
    let listed = client.ok("LIST \"\" *").await;
    assert_eq!(listed.lines_with("\\Sent"), ["* LIST (\\HasNoChildren \\Sent) \"/\" \"Sent\""]);
    assert_eq!(listed.lines_with("\"Work\""), ["* LIST (\\NonExistent \\Noselect \\HasChildren) \"/\" \"Work\""]);
    assert_eq!(client.ok("LIST \"\" \"\"").await.only(), "* LIST (\\Noselect) \"/\" \"\"");
    client.ok("CREATE \"&U,BTFw-/\"").await;
    client.refused("CREATE \"&U,BTFw-\"", "NO [ALREADYEXISTS]").await;
    client.ok("RENAME \"&U,BTFw-\" Taipei").await;
    assert_eq!(client.ok("LIST \"\" Tai*").await.untagged.len(), 1);
    client.ok("DELETE Taipei").await;
    client.refused("DELETE Taipei", "NO [NONEXISTENT]").await;
    client.refused("RENAME INBOX Old", "NO [CANNOT] This folder keeps its name").await;
}

#[tokio::test]
async fn subscriptions_are_kept() {
    let server = TestServer::start();
    let mut client = server.signed_in().await;
    client.ok("UNSUBSCRIBE Sent").await;
    assert!(client.ok("LSUB \"\" *").await.lines_with("Sent").is_empty());
    client.ok("SUBSCRIBE Sent").await;
    assert_eq!(client.ok("LSUB \"\" *").await.lines_with("Sent").len(), 1);
    client.refused("SUBSCRIBE Nowhere", "NO [NONEXISTENT]").await;
}

#[tokio::test]
async fn the_status_of_folders_comes_with_the_list() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", &letter("one"));
    server.mailbox.add_flagged("INBOX", SystemFlags::SEEN, &letter("two"));
    let mut client = server.signed_in().await;
    let status = client.ok("STATUS INBOX (MESSAGES UNSEEN UIDNEXT UIDVALIDITY RECENT)").await;
    assert_eq!(status.only(), "* STATUS \"INBOX\" (MESSAGES 2 UNSEEN 1 UIDNEXT 3 UIDVALIDITY 700 RECENT 0)");
    let listed = client.ok("LIST \"\" % RETURN (STATUS (MESSAGES))").await;
    let counts = listed.lines_with("* STATUS");
    assert_eq!(counts, [
        "* STATUS \"INBOX\" (MESSAGES 2)",
        "* STATUS \"Sent\" (MESSAGES 0)",
        "* STATUS \"Trash\" (MESSAGES 0)",
    ]);
    client.refused("STATUS Nowhere (MESSAGES)", "NO [NONEXISTENT]").await;
}

#[tokio::test]
async fn an_opened_folder_is_described() {
    let server = TestServer::start();
    server.mailbox.add_flagged("INBOX", SystemFlags::SEEN, &letter("one"));
    server.mailbox.add("INBOX", &letter("two"));
    let mut client = server.signed_in().await;
    let opened = client.ok("SELECT INBOX").await;
    assert_eq!(opened.status, "OK [READ-WRITE] The folder is open");
    let flags = "\\Answered \\Flagged \\Deleted \\Seen \\Draft";
    let expected = [
        format!("* FLAGS ({flags})"),
        format!("* OK [PERMANENTFLAGS ({flags} \\*)] These flags are kept"),
        "* 2 EXISTS".to_owned(),
        "* 0 RECENT".to_owned(),
        "* OK [UNSEEN 2] The first unseen message".to_owned(),
        "* OK [UIDVALIDITY 700] UIDs are valid".to_owned(),
        "* OK [UIDNEXT 3] The next UID".to_owned(),
        format!("* OK [HIGHESTMODSEQ {}] The latest change", server.mailbox.mod_sequence()),
    ];
    assert_eq!(opened.untagged, expected);
    let looked_at = client.ok("EXAMINE INBOX").await;
    assert!(looked_at.status.starts_with("OK [READ-ONLY]"));
    assert_eq!(looked_at.lines_with("PERMANENTFLAGS ()").len(), 1);
    client.refused("SELECT Nowhere", "NO [NONEXISTENT]").await;
    client.refused("FETCH 1 FLAGS", "BAD No folder is selected").await;
}

#[tokio::test]
async fn a_folder_is_closed_with_or_without_deleting() {
    let server = TestServer::start();
    for subject in ["one", "two"] {
        server.mailbox.add_flagged("INBOX", SystemFlags::DELETED, &letter(subject));
    }

    let mut client = server.opened("INBOX").await;
    client.ok("UNSELECT").await;
    client.refused("CLOSE", "BAD").await;
    client.ok("EXAMINE INBOX").await;
    client.ok("CLOSE").await;
    assert_eq!(server.mailbox.contents_of("INBOX").len(), 2);
    client.ok("SELECT INBOX").await;
    assert!(client.ok("CLOSE").await.untagged.is_empty());
    assert!(server.mailbox.contents_of("INBOX").is_empty());
}

#[tokio::test]
async fn the_quota_is_told_in_kibibytes() {
    let server = TestServer::start();
    let mut client = server.signed_in().await;
    let quota = client.ok("GETQUOTAROOT INBOX").await;
    assert_eq!(quota.untagged, ["* QUOTAROOT \"INBOX\" \"\"", "* QUOTA \"\" (STORAGE 2 1024)"]);
    server.mailbox.set_quota_limit(None);
    assert_eq!(client.ok("GETQUOTA \"\"").await.only(), "* QUOTA \"\" ()");
    client.refused("GETQUOTA other", "NO [NONEXISTENT]").await;
    assert_eq!(client.ok("NAMESPACE").await.only(), "* NAMESPACE ((\"\" \"/\")) NIL NIL");
}

#[tokio::test]
async fn a_reader_changes_nothing() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", &letter("one"));
    server.mailbox.set_access(Access::ReadOnly);
    let mut client = server.signed_in().await;
    assert!(client.ok("SELECT INBOX").await.status.starts_with("OK [READ-ONLY]"));
    let refused = [
        "CREATE New",
        "DELETE Work/2026",
        "RENAME Work/2026 New",
        "SUBSCRIBE Sent",
        "STORE 1 +FLAGS (\\Seen)",
        "COPY 1 Sent",
        "MOVE 1 Sent",
        "EXPUNGE",
        "APPEND INBOX {1+}\r\nx",
    ];
    for command in refused {
        client.refused(command, "NO [NOPERM]").await;
    }

    assert!(client.ok("FETCH 1 BODY[TEXT]").await.lines_with("FLAGS").is_empty());
    client.ok("CLOSE").await;
    let flags = server.mailbox.flags_in("INBOX");
    assert!(flags.iter().all(|(_, flags)| flags.system.is_empty()), "{flags:?}");
}
