use eggmail_imap_server::SystemFlags;

use crate::support::{TestServer, letter};

#[tokio::test]
async fn searches_find_messages_by_every_criterion() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", &letter("lunch"));
    server.mailbox.add_flagged("INBOX", SystemFlags::SEEN | SystemFlags::FLAGGED, &letter("dinner"));
    let listed = letter("breakfast").replacen("Subject", "List-Id: <food.example.net>\r\nSubject", 1);
    server.mailbox.add("INBOX", &listed);
    let mut client = server.opened("INBOX").await;
    let cases = [
        ("ALL", "1 2 3"),
        ("UNSEEN", "1 3"),
        ("SEEN FLAGGED", "2"),
        ("NOT FLAGGED", "1 3"),
        ("OR SUBJECT lunch SUBJECT DINNER", "1 2"),
        ("FROM bob TO anna@", "1 2 3"),
        ("FROM carol", ""),
        ("BODY \"About lunch\"", "1"),
        ("2:* NOT TEXT dinner", "3"),
        ("UID 1,3", "1 3"),
        ("HEADER List-Id food", "3"),
        ("HEADER List-Id \"\"", "3"),
        ("HEADER Message-ID <dinner@example.net>", "2"),
        ("SENTON 4-Dec-2026 ON 5-Dec-2026", "1 2 3"),
        ("SINCE 6-Dec-2026", ""),
        ("LARGER 1000", ""),
        ("CHARSET UTF-8 SMALLER 1000 UNSEEN", "1 3"),
    ];
    for has_header_blocks in [true, false] {
        if !has_header_blocks {
            server.mailbox.forget_header_blocks();
        }

        for (criteria, expected) in cases {
            let expected = format!("* SEARCH {expected}");
            let answer = client.ok(&format!("SEARCH {criteria}")).await;
            assert_eq!(answer.only(), expected.trim_end(), "{criteria}");
        }
    }
}

#[tokio::test]
async fn uids_are_found_instead_of_numbers_when_asked() {
    let server = TestServer::start();
    for subject in ["one", "two", "three"] {
        server.mailbox.add("INBOX", &letter(subject));
    }

    server.mailbox.remove("INBOX", &[1]);
    let mut client = server.opened("INBOX").await;
    assert_eq!(client.ok("SEARCH SUBJECT t").await.only(), "* SEARCH 1 2");
    assert_eq!(client.ok("SEARCH 1:2 UID 3:* NOT 1").await.only(), "* SEARCH 2");
    assert_eq!(client.ok("UID SEARCH SUBJECT t").await.only(), "* SEARCH 2 3");
}

#[tokio::test]
async fn searches_beyond_the_limits_are_refused() {
    let server = TestServer::start();
    let mut client = server.opened("INBOX").await;
    client.refused("SEARCH CHARSET KOI8-R SUBJECT x", "NO [BADCHARSET (US-ASCII UTF-8)]").await;
    let texts: Vec<String> = (0..51).map(|number| format!("TEXT word{number}")).collect();
    client.refused(&format!("SEARCH {}", texts.join(" ")), "NO [LIMIT]").await;
    let sets: Vec<String> = (1..=51).map(|number| format!("UID 1:{number}")).collect();
    client.refused(&format!("SEARCH {}", sets.join(" ")), "NO [LIMIT]").await;
    client.refused(&format!("SEARCH{}", " SEEN".repeat(501)), "NO [LIMIT]").await;
    client.ok(&format!("SEARCH{}", " UID 1:5".repeat(400))).await;
    client.refused("SEARCH 9", "BAD").await;
    assert_eq!(client.ok("SEARCH ALL").await.only(), "* SEARCH");
}

#[tokio::test]
async fn a_large_folder_is_searched_and_listed_in_parts() {
    let server = TestServer::start();
    for number in 1..=2500 {
        let flags = if number % 2 == 0 { SystemFlags::SEEN } else { SystemFlags::NONE };
        server.mailbox.add_flagged("INBOX", flags, "Subject: x\r\n\r\ny");
    }

    let mut client = server.opened("INBOX").await;
    let unseen = client.ok("SEARCH UNSEEN SUBJECT x").await;
    assert_eq!(unseen.only().split(' ').count(), 2 + 1250);
    let numbers = unseen.only()["* SEARCH ".len()..].replace(' ', ",");
    assert_eq!(client.ok(&format!("FETCH {numbers} (UID FLAGS)")).await.untagged.len(), 1250);
    assert_eq!(client.ok("FETCH 1:* (UID ENVELOPE)").await.untagged.len(), 2500);
}
