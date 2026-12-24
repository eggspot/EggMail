use eggmail_imap_server::SystemFlags;

use crate::support::{TestServer, letter};

const WITH_PARTS: &str = "Subject: Parts\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
    --b\r\nContent-Type: text/plain\r\n\r\nhello\r\n\
    --b\r\nContent-Type: application/pdf; name=a.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\nQUJDREVG\r\n--b--\r\n";

#[tokio::test]
async fn a_message_list_is_fetched_in_one_go() {
    let server = TestServer::start();
    let content = letter("one");
    server.mailbox.add_flagged("INBOX", SystemFlags::FLAGGED, &content);
    let mut client = server.opened("INBOX").await;
    let answer = client.ok("FETCH 1:* (UID FLAGS INTERNALDATE RFC822.SIZE ENVELOPE)").await;
    let bob = "((\"Bob\" NIL \"bob\" \"example.net\"))";
    let expected = format!(
        "* 1 FETCH (UID 1 FLAGS (\\Flagged) INTERNALDATE \" 5-Dec-2026 03:04:05 +0000\" RFC822.SIZE {} \
         ENVELOPE (\"Fri, 04 Dec 2026 23:59:00 +0000\" \"one\" {bob} {bob} {bob} \
         ((NIL NIL \"anna\" \"example.org\")) NIL NIL NIL \"<one@example.net>\"))",
        content.len()
    );
    assert_eq!(answer.only(), expected);
    assert_eq!(server.mailbox.content_reads(), 0);
}

#[tokio::test]
async fn header_fields_are_read_without_the_body() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", &letter("one"));
    let mut client = server.opened("INBOX").await;
    let command = "UID FETCH 1 (BODY.PEEK[HEADER.FIELDS (SUBJECT Cc)])";
    let expected = "* 1 FETCH (UID 1 BODY[HEADER.FIELDS (SUBJECT Cc)] {16}\r\nSubject: one\r\n\r\n)";
    assert_eq!(client.ok(command).await.only(), expected);
    assert_eq!(server.mailbox.content_reads(), 0);
    server.mailbox.forget_header_blocks();
    assert_eq!(client.ok(command).await.only(), expected);
    assert_eq!(server.mailbox.content_reads(), 1);
}

#[tokio::test]
async fn reading_a_message_marks_it_as_seen_unless_the_client_only_peeks() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", "A: b\r\n\r\ntext");
    let mut client = server.opened("INBOX").await;
    assert_eq!(client.ok("FETCH 1 BODY.PEEK[]").await.only(), "* 1 FETCH (BODY[] {12}\r\nA: b\r\n\r\ntext)");
    assert!(server.mailbox.flags_in("INBOX")[0].1.system.is_empty());
    let read = client.ok("FETCH 1 BODY[TEXT]").await;
    assert_eq!(read.only(), "* 1 FETCH (BODY[TEXT] {4}\r\ntext FLAGS (\\Seen))");
    assert_eq!(server.mailbox.flags_in("INBOX")[0].1.system, SystemFlags::SEEN);
    assert_eq!(client.ok("FETCH 1 RFC822.TEXT").await.only(), "* 1 FETCH (RFC822.TEXT {4}\r\ntext)");
    assert!(client.ok("NOOP").await.untagged.is_empty());
}

#[tokio::test]
async fn parts_are_read_alone_and_in_pieces() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", WITH_PARTS);
    let mut client = server.opened("INBOX").await;
    let cases = [
        ("BODY.PEEK[1]", "BODY[1] {5}\r\nhello"),
        ("BODY.PEEK[2]", "BODY[2] {8}\r\nQUJDREVG"),
        ("BODY.PEEK[2]<0.3>", "BODY[2]<0> {3}\r\nQUJ"),
        ("BODY.PEEK[2]<3.100>", "BODY[2]<3> {5}\r\nDREVG"),
        ("BODY.PEEK[2]<100.5>", "BODY[2]<100> {0}\r\n"),
        ("BODY.PEEK[1]<1.2>", "BODY[1]<1> {2}\r\nel"),
        ("BODY.PEEK[1.MIME]", "BODY[1.MIME] {28}\r\nContent-Type: text/plain\r\n\r\n"),
        ("BODY.PEEK[7]", "BODY[7] NIL"),
        ("(BODY.PEEK[1] BODY.PEEK[2])", "BODY[1] {5}\r\nhello BODY[2] {8}\r\nQUJDREVG"),
    ];
    for (items, expected) in cases {
        assert_eq!(client.ok(&format!("FETCH 1 {items}")).await.only(), format!("* 1 FETCH ({expected})"), "{items}");
    }

    let structure = client.ok("FETCH 1 BODYSTRUCTURE").await;
    assert!(structure.only().contains("\"APPLICATION\" \"PDF\" (\"NAME\" \"a.pdf\")"), "{structure:?}");
}

#[tokio::test]
async fn a_message_read_in_pieces_is_loaded_once() {
    let server = TestServer::start();
    let body = "0123456789".repeat(50_000);
    server.mailbox.add("INBOX", &format!("A: b\r\n\r\n{body}"));
    let mut client = server.opened("INBOX").await;
    let mut read = String::new();
    for start in (0..500_008).step_by(100_000) {
        let answer = client.ok(&format!("FETCH 1 BODY.PEEK[]<{start}.100000>")).await;
        let (_, piece) = answer.only().split_once("\r\n").expect("a literal");
        read.push_str(piece.strip_suffix(')').expect("the end of the answer"));
    }

    assert_eq!(read, format!("A: b\r\n\r\n{body}"));
    assert_eq!(server.mailbox.content_reads(), 1);
}

#[tokio::test]
async fn a_message_that_cannot_be_read_does_not_hide_the_others() {
    let server = TestServer::start();
    for subject in ["one", "two", "three"] {
        server.mailbox.add("INBOX", &letter(subject));
    }

    server.mailbox.lose_content("INBOX", 2);
    let mut client = server.opened("INBOX").await;
    let answer = client.refused("FETCH 1:3 (UID BODY.PEEK[TEXT])", "NO [UNAVAILABLE]").await;
    assert_eq!(answer.untagged.len(), 2);
    server.mailbox.set_reachable(false);
    client.refused("FETCH 1:3 FLAGS", "NO [UNAVAILABLE]").await;
    server.mailbox.set_reachable(true);
    client.ok("FETCH 1:3 FLAGS").await;
}

#[tokio::test]
async fn nul_never_reaches_a_client() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", "A: b\r\n\r\nx\0y");
    let mut client = server.opened("INBOX").await;
    let answer = client.ok("FETCH 1 BODY.PEEK[TEXT]").await;
    assert!(answer.only().starts_with("* 1 FETCH (BODY[TEXT] {3}\r\nx") && !answer.only().contains('\0'));
}

#[tokio::test]
async fn numbers_beyond_the_folder_are_refused_and_unknown_uids_ignored() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", &letter("one"));
    let mut client = server.opened("INBOX").await;
    client.refused("FETCH 2 FLAGS", "BAD").await;
    assert!(client.ok("UID FETCH 7,8 FLAGS").await.untagged.is_empty());
    client.ok("SELECT Trash").await;
    assert!(client.ok("FETCH 1:* FLAGS").await.untagged.is_empty());
}
