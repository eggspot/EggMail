use bytes::Bytes;
use eggmail_core::ids;
use eggmail_storage::records::{
    BodyKind, BodyReference, MailChanges, MailContact, MailDestination, MailFlags, MailFolderRole, MailHeaderBlock,
    MailMessage, MailMessageKind, MailQuery, MailThread, MailUidEntry, MailUids, MailUpdate, NewMailMessage,
    StoredBody,
};
use eggmail_storage::rules::search_terms;
use uuid::Uuid;

use crate::harness::{DAY, MINUTE, START, sorted};
use crate::mail::{TestMailbox, new_message};

struct Letter {
    subject: &'static str,
    text: &'static str,
    from: &'static str,
    name: &'static str,
    folder: MailFolderRole,
    flags: MailFlags,
    attachments: i64,
}

const LETTERS: [Letter; 6] = [
    Letter {
        subject: "Báo cáo tháng 10",
        text: "Đây là báo cáo của phòng kế toán.",
        from: "lan@example.vn",
        name: "Nguyen Thi Lan",
        folder: MailFolderRole::Inbox,
        flags: MailFlags::NONE,
        attachments: 1,
    },
    Letter {
        subject: "Straße und Müller",
        text: "Die Rechnung Nr. 2026-10 liegt bei.",
        from: "mueller@example.de",
        name: "Jörg Müller",
        folder: MailFolderRole::Inbox,
        flags: MailFlags::SEEN,
        attachments: 2,
    },
    Letter {
        subject: "東京の会議",
        text: "明日の会議は中止です。",
        from: "sato@example.jp",
        name: "佐藤",
        folder: MailFolderRole::Archive,
        flags: MailFlags::FLAGGED,
        attachments: 0,
    },
    Letter {
        subject: "Invoice 42",
        text: "Payment is due. It's \"urgent\" & final: a*b (c) | d!",
        from: "billing@example.com",
        name: "Billing Team",
        folder: MailFolderRole::Inbox,
        flags: MailFlags::NONE,
        attachments: 0,
    },
    Letter {
        subject: "You won an invoice",
        text: "Click here",
        from: "winner@spam.example",
        name: "Winner",
        folder: MailFolderRole::Spam,
        flags: MailFlags::NONE,
        attachments: 0,
    },
    Letter {
        subject: "Old invoice",
        text: "Deleted long ago",
        from: "billing@example.com",
        name: "Billing Team",
        folder: MailFolderRole::Trash,
        flags: MailFlags::SEEN,
        attachments: 0,
    },
];

async fn add_letters(mailbox: &TestMailbox<'_>) -> Vec<Uuid> {
    let mut added = Vec::new();
    for letter in &LETTERS {
        mailbox.store.clock.advance(MINUTE);
        let message = NewMailMessage {
            destination: MailDestination::Role(letter.folder),
            from_address: Some(letter.from.to_owned()),
            from_name: Some(letter.name.to_owned()),
            flags: letter.flags,
            attachment_count: letter.attachments,
            search_terms: search_terms::of([letter.subject, letter.from, letter.text]),
            ..mailbox.message(letter.subject)
        };
        added.push(mailbox.add(message).await.id);
    }

    added
}

async fn found(mailbox: &TestMailbox<'_>, query: MailQuery) -> Vec<Uuid> {
    let page = mailbox.store.mail.search(mailbox.id, &query).await.expect("the search is answered");
    page.items.into_iter().map(|message| message.id).collect()
}

async fn changes(mailbox: &TestMailbox<'_>, since: i64, limit: usize) -> MailChanges {
    mailbox.store.mail.changes(mailbox.id, since, limit).await.expect("the changes are readable")
}

fn text(text: &str) -> MailQuery {
    MailQuery { text: Some(text.to_owned()), ..MailQuery::default() }
}

on_every_store! {
    async fn threads_are_listed_newest_first_and_page_by_page(store) {
        let mailbox = TestMailbox::create(&store).await;
        let mut first_messages = Vec::new();
        for number in 0..7 {
            store.clock.advance(MINUTE);
            let message_id_header = Some(format!("<{number}@x>"));
            first_messages.push(mailbox.add(NewMailMessage { message_id_header, ..mailbox.message("Topic") }).await);
        }

        store.clock.advance(MINUTE);
        let reply = NewMailMessage {
            in_reply_to: Some("<2@x>".to_owned()),
            flags: MailFlags::SEEN,
            ..mailbox.message("Re: Topic")
        };
        let reply = mailbox.add(reply).await;
        let inbox = mailbox.folder(MailFolderRole::Inbox).await.id;
        let mut listed = Vec::new();
        let mut cursor = None;
        loop {
            let page = store.mail.threads(mailbox.id, inbox, 3, cursor.as_deref()).await.expect("readable");
            assert!(page.items.len() <= 3);
            listed.extend(page.items);
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }

        let expected = [2, 6, 5, 4, 3, 1, 0].map(|number: usize| first_messages[number].thread_id);
        assert_eq!(listed.iter().map(|thread| thread.id).collect::<Vec<_>>(), expected);
        let answered = &listed[0];
        assert_eq!((answered.message_count, answered.unseen_count, &answered.latest), (2, 1, &reply));
        assert_eq!(answered.latest_at, reply.received_at);
        let conversation = store.mail.thread_messages(mailbox.id, answered.id).await.expect("readable");
        assert_eq!(conversation, [first_messages[2].clone(), reply.clone()]);

        let broken = store.mail.threads(mailbox.id, inbox, 3, Some("not a cursor")).await.expect("answered");
        assert!(broken.items.is_empty() && broken.next_cursor.is_none());
    }

    async fn a_thread_is_counted_in_each_folder_it_has_mail_in(store) {
        let mailbox = TestMailbox::create(&store).await;
        let question = NewMailMessage { message_id_header: Some("<1@x>".to_owned()), ..mailbox.message("Question") };
        let question = mailbox.add(question).await;
        store.clock.advance(MINUTE);
        let answer = NewMailMessage {
            in_reply_to: Some("<1@x>".to_owned()),
            destination: MailDestination::Role(MailFolderRole::Sent),
            flags: MailFlags::SEEN,
            ..mailbox.message("Re: Question")
        };
        let answer = mailbox.add(answer).await;
        let threads = async |role| {
            let folder = mailbox.folder(role).await.id;
            let page = store.mail.threads(mailbox.id, folder, 10, None).await.expect("readable");
            let summary = |thread: MailThread| {
                (thread.id, thread.latest.id, thread.message_count, thread.unseen_count)
            };
            page.items.into_iter().map(summary).collect::<Vec<_>>()
        };
        assert_eq!(threads(MailFolderRole::Inbox).await, [(question.id, question.id, 1, 1)]);
        assert_eq!(threads(MailFolderRole::Sent).await, [(question.id, answer.id, 1, 0)]);

        mailbox.update(&[question.id], MailUpdate { set: MailFlags::SEEN, ..MailUpdate::default() }).await;
        assert_eq!(threads(MailFolderRole::Inbox).await, [(question.id, question.id, 1, 0)]);
        mailbox.move_to(&[question.id, answer.id], MailFolderRole::Archive).await;
        assert!(threads(MailFolderRole::Inbox).await.is_empty());
        assert!(threads(MailFolderRole::Sent).await.is_empty());
        assert_eq!(threads(MailFolderRole::Archive).await, [(question.id, answer.id, 2, 0)]);
        mailbox.delete(&[answer.id]).await;
        assert_eq!(threads(MailFolderRole::Archive).await, [(question.id, question.id, 1, 0)]);
    }

    async fn the_messages_of_listed_threads_are_known_by_sender_and_state(store) {
        let mailbox = TestMailbox::create(&store).await;
        let question = NewMailMessage {
            message_id_header: Some("<q@x>".to_owned()),
            attachment_count: 2,
            ..mailbox.message("Question")
        };
        let question = mailbox.add(question).await;
        let answer = |kind, role, flags, from: &str| NewMailMessage {
            kind,
            destination: MailDestination::Role(role),
            flags,
            from_name: None,
            from_address: Some(from.to_owned()),
            in_reply_to: Some("<q@x>".to_owned()),
            ..mailbox.message("Re: Question")
        };
        let (sent, draft) = (MailMessageKind::Sent, MailMessageKind::Draft);
        let mut added = vec![question.id];
        for reply in [
            answer(sent, MailFolderRole::Sent, MailFlags::SEEN | MailFlags::FLAGGED, "anna@example.com"),
            answer(draft, MailFolderRole::Drafts, MailFlags::SEEN | MailFlags::DRAFT, "anna@example.com"),
            answer(sent, MailFolderRole::Trash, MailFlags::SEEN, "gone@example.com"),
        ] {
            store.clock.advance(MINUTE);
            added.push(mailbox.add(NewMailMessage { received_at: store.now(), ..reply }).await.id);
        }

        let other = mailbox.add_one("Other").await;
        let threads = [question.thread_id];
        let entries = async |role, threads: &[Uuid]| {
            let folder = mailbox.folder(role).await.id;
            store.mail.thread_entries(mailbox.id, folder, threads).await.expect("readable")
        };
        let shown = entries(MailFolderRole::Inbox, &threads).await;
        assert!(shown.iter().all(|entry| entry.thread_id == question.thread_id));
        let states: Vec<_> = shown
            .iter()
            .map(|entry| (entry.kind, entry.is_flagged, entry.is_draft, entry.has_attachment))
            .collect();
        let expected =
            [(MailMessageKind::Received, false, false, true), (sent, true, false, false), (draft, false, true, false)];
        assert_eq!(states, expected);
        assert_eq!(shown[1].from_address.as_deref(), Some("anna@example.com"));
        assert_eq!(entries(MailFolderRole::Trash, &threads).await.len(), 4);
        assert!(entries(MailFolderRole::Inbox, &[]).await.is_empty());

        let of_threads = async |role, threads: &[Uuid]| {
            let folder = mailbox.folder(role).await.id;
            store.mail.messages_of_threads(mailbox.id, folder, threads).await.expect("readable")
        };
        assert_eq!(of_threads(MailFolderRole::Inbox, &threads).await, [question.id]);
        assert_eq!(of_threads(MailFolderRole::Sent, &threads).await, [added[1]]);
        assert_eq!(of_threads(MailFolderRole::Inbox, &[question.thread_id, other.thread_id]).await.len(), 2);
        assert!(of_threads(MailFolderRole::Inbox, &[]).await.is_empty());

        let wanted = [added[2], other.id, ids::new_id()];
        let found = store.mail.messages(mailbox.id, &wanted).await.expect("readable");
        assert_eq!(sorted(found.iter().map(|message| message.id)), sorted(wanted[..2].to_vec()));
    }

    async fn the_unseen_mail_of_several_inboxes_is_counted_at_once(store) {
        let (first, second) = (TestMailbox::create(&store).await, TestMailbox::create(&store).await);
        first.add_one("One").await;
        first.add_one("Two").await;
        first.add(NewMailMessage { flags: MailFlags::SEEN, ..first.message("Read") }).await;
        let spam =
            NewMailMessage { destination: MailDestination::Role(MailFolderRole::Spam), ..second.message("Spam") };
        second.add(spam).await;
        let unseen = store.mail.unseen_in_inboxes(&[first.id, second.id, ids::new_id()]).await.expect("readable");
        assert_eq!(sorted(unseen), sorted(vec![(first.id, 2), (second.id, 0)]));
        assert!(store.mail.unseen_in_inboxes(&[]).await.expect("readable").is_empty());
    }

    async fn words_are_found_by_their_beginning_without_accents_or_case(store) {
        let mailbox = TestMailbox::create(&store).await;
        let letters = add_letters(&mailbox).await;
        for (words, expected) in [
            ("báo cáo", vec![0]),
            ("BAO CAO", vec![0]),
            ("ke toan", vec![0]),
            ("đây", vec![0]),
            ("day", vec![0]),
            ("strasse", vec![1]),
            ("Muller", vec![1]),
            ("rech", vec![1]),
            ("2026-10", vec![1]),
            ("会議", vec![2]),
            ("東京", vec![2]),
            ("invoice", vec![3]),
            ("inv 42", vec![3]),
            ("voice", vec![]),
            ("invoice missing", vec![]),
            ("billing@example.com", vec![3]),
            ("example", vec![3, 2, 1, 0]),
            ("it's \"urgent\"", vec![3]),
            ("a*b (c) | d!", vec![3]),
            ("' OR 1=1 --", vec![]),
            ("\"' & | ! ( ) * :", vec![]),
            ("   ", vec![3, 2, 1, 0]),
        ] {
            let expected: Vec<Uuid> = expected.into_iter().map(|number: usize| letters[number]).collect();
            assert_eq!(found(&mailbox, text(words)).await, expected, "{words}");
        }

        let other = TestMailbox::create(&store).await;
        assert!(found(&other, text("invoice")).await.is_empty());
    }

    async fn a_search_is_narrowed_by_its_conditions(store) {
        let mailbox = TestMailbox::create(&store).await;
        let letters = add_letters(&mailbox).await;
        let spam = mailbox.folder(MailFolderRole::Spam).await.id;
        let inbox = mailbox.folder(MailFolderRole::Inbox).await.id;
        let all = MailQuery::default;
        for (query, expected) in [
            (all(), vec![3, 2, 1, 0]),
            (MailQuery { includes_discarded: true, ..all() }, vec![5, 4, 3, 2, 1, 0]),
            (MailQuery { includes_discarded: true, ..text("invoice") }, vec![5, 4, 3]),
            (MailQuery { folder_id: Some(spam), ..all() }, vec![4]),
            (MailQuery { folder_id: Some(inbox), ..all() }, vec![3, 1, 0]),
            (MailQuery { from: Some("EXAMPLE.DE".to_owned()), ..all() }, vec![1]),
            (MailQuery { from: Some("nguyen THI".to_owned()), ..all() }, vec![0]),
            (MailQuery { from: Some("佐藤".to_owned()), ..all() }, vec![2]),
            (MailQuery { from: Some("%".to_owned()), ..all() }, vec![]),
            (MailQuery { from: Some("a\0b".to_owned()), ..all() }, vec![]),
            (MailQuery { is_seen: Some(true), ..all() }, vec![1]),
            (MailQuery { is_seen: Some(false), ..all() }, vec![3, 2, 0]),
            (MailQuery { is_flagged: Some(true), ..all() }, vec![2]),
            (MailQuery { has_attachment: Some(true), ..all() }, vec![1, 0]),
            (MailQuery { has_attachment: Some(false), ..all() }, vec![3, 2]),
            (MailQuery { after: Some(START + 3 * MINUTE), ..all() }, vec![3, 2]),
            (MailQuery { before: Some(START + 3 * MINUTE), ..all() }, vec![1, 0]),
            (MailQuery { is_seen: Some(false), has_attachment: Some(true), ..text("bao") }, vec![0]),
            (MailQuery { cursor: Some("not a cursor".to_owned()), ..all() }, vec![]),
        ] {
            let expected: Vec<Uuid> = expected.into_iter().map(|number: usize| letters[number]).collect();
            assert_eq!(found(&mailbox, query.clone()).await, expected, "{query:?}");
        }
    }

    async fn a_search_goes_on_where_the_page_before_ended(store) {
        let mailbox = TestMailbox::create(&store).await;
        let mut added = Vec::new();
        for number in 0..9 {
            if number % 3 == 0 {
                store.clock.advance(MINUTE);
            }

            added.push(mailbox.add_one("Weekly report").await);
        }

        let mut query = MailQuery { limit: 2, ..text("weekly") };
        let mut listed = Vec::new();
        loop {
            let page = store.mail.search(mailbox.id, &query).await.expect("the search is answered");
            listed.extend(page.items);
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                break;
            }
        }

        added.sort_by_key(|message| std::cmp::Reverse((message.received_at, message.id)));
        assert_eq!(listed, added);
    }

    async fn a_message_that_moved_or_went_is_found_where_it_is(store) {
        let mailbox = TestMailbox::create(&store).await;
        let (kept, gone) = (mailbox.add_one("Contract A").await, mailbox.add_one("Contract B").await);
        mailbox.delete(&[gone.id]).await;
        assert_eq!(found(&mailbox, text("contract")).await, [kept.id]);
        mailbox.move_to(&[kept.id], MailFolderRole::Trash).await;
        assert!(found(&mailbox, text("contract")).await.is_empty());
        mailbox.move_to(&[kept.id], MailFolderRole::Archive).await;
        assert_eq!(found(&mailbox, text("contract")).await, [kept.id]);

        let archive = mailbox.folder(MailFolderRole::Archive).await.id;
        store.clock.advance(MINUTE);
        let copied = store.mail.copy(mailbox.id, &[kept.id], archive, None, store.now()).await.expect("answered");
        mailbox.delete(&[kept.id]).await;
        assert_eq!(found(&mailbox, text("contract")).await, [copied.changed[0].message.id]);
    }

    async fn a_mail_client_reads_a_folder_by_uid(store) {
        let mailbox = TestMailbox::create(&store).await;
        let mut messages = Vec::new();
        for subject in ["One", "Two", "Three", "Four", "Five"] {
            messages.push(mailbox.add_one(subject).await);
        }

        mailbox.delete(&[messages[1].id]).await;
        let add_keywords = vec!["$label1".to_owned()];
        let update = MailUpdate { set: MailFlags::SEEN, add_keywords, ..MailUpdate::default() };
        let changed: MailMessage = mailbox.update(&[messages[3].id], update).await.changed[0].message.clone();
        let inbox = changed.folder_id;
        let read = async |uids: MailUids, changed_since, limit| -> Vec<i64> {
            let found = store.mail.folder_messages(mailbox.id, inbox, &uids, changed_since, limit).await;
            found.expect("the folder is readable").into_iter().map(|message| message.uid).collect()
        };
        assert_eq!(read(MailUids::ALL, 0, 100).await, [1, 3, 4, 5]);
        assert_eq!(read(MailUids::Range(2..=4), 0, 100).await, [3, 4]);
        assert_eq!(read(MailUids::Listed(vec![5, 2, 1]), 0, 100).await, [1, 5]);
        assert_eq!(read(MailUids::Listed(Vec::new()), 0, 100).await, [] as [i64; 0]);
        assert_eq!(read(MailUids::ALL, 0, 2).await, [1, 3]);
        assert_eq!(read(MailUids::ALL, messages[4].change_sequence, 100).await, [4]);

        let uids = async |uids: MailUids, changed_since| -> Vec<MailUidEntry> {
            store.mail.uids(mailbox.id, inbox, &uids, changed_since).await.expect("the uids are readable")
        };
        let entries = uids(MailUids::ALL, 0).await;
        assert_eq!(entries.iter().map(|entry| entry.uid).collect::<Vec<_>>(), [1, 3, 4, 5]);
        assert_eq!(uids(MailUids::ALL, messages[4].change_sequence).await, entries[2..3]);
        assert_eq!(uids(MailUids::Listed(vec![4]), 0).await, entries[2..3]);
        assert_eq!(uids(MailUids::Range(5..=5), 0).await, entries[3..]);
        let expected = MailUidEntry {
            uid: 4,
            message_id: changed.id,
            change_sequence: changed.change_sequence,
            flags: MailFlags::SEEN,
            keywords: "$label1".to_owned(),
        };
        assert_eq!(entries[2], expected);
        for (since, expected) in [(0, vec![2]), (changed.change_sequence, vec![])] {
            let removed = store.mail.removed_uids(mailbox.id, inbox, since).await.expect("readable");
            assert_eq!(removed, Some(expected));
        }
    }

    async fn a_folder_is_searched_for_words_by_uid(store) {
        let mailbox = TestMailbox::create(&store).await;
        add_letters(&mailbox).await;
        let inbox = mailbox.folder(MailFolderRole::Inbox).await.id;
        let other = TestMailbox::create(&store).await;
        other.add_one("Another invoice").await;
        for (text, expected) in
            [("invoice", vec![3]), ("INVO pay", vec![3]), ("rechnung", vec![2]), ("winner", vec![]), ("--", vec![])]
        {
            let found = store.mail.uids_with_text(mailbox.id, inbox, text).await.expect("the search is answered");
            assert_eq!(found, expected, "{text}");
        }
    }

    async fn the_headers_of_a_message_stay_readable_when_its_body_is_an_object(store) {
        let mailbox = TestMailbox::create(&store).await;
        let long_header = format!("Subject: Long\r\nX-Long: {}\r\n\r\nBody", "x".repeat(70_000));
        let longest_header = format!("X-Long: {}\r\n\r\nBody", "x".repeat(65_536 - 9));
        let raws = [
            ("Subject: Hello\r\n\r\nBody\r\n\r\nMore".to_owned(), Some("Subject: Hello\r\n\r\n".len())),
            ("Subject: No body\r\n".to_owned(), None),
            (long_header, None),
            (longest_header, Some(65_536 + 3)),
        ];
        let mut expected = Vec::new();
        for (raw, header_length) in raws {
            for object_key in [None, Some(format!("mail/{}", expected.len()))] {
                let raw = Bytes::from(raw.clone());
                let message = NewMailMessage { raw: raw.clone(), object_key, ..mailbox.message("Hello") };
                let message_id = mailbox.add(message).await.id;
                let header = header_length.map(|length| raw.slice(..length));
                expected.push(MailHeaderBlock { uid: expected.len() as i64 + 1, message_id, header });
            }
        }

        let inbox = mailbox.folder(MailFolderRole::Inbox).await.id;
        let headers = async |uids: MailUids| -> Vec<MailHeaderBlock> {
            store.mail.headers(mailbox.id, inbox, &uids).await.expect("the headers are readable")
        };
        assert_eq!(headers(MailUids::ALL).await, expected);
        assert_eq!(headers(MailUids::Listed(vec![2])).await, expected[1..2]);
        for body in store.bodies.bodies_to_move(BodyKind::Mail, 100).await.expect("the bodies are readable") {
            let BodyReference::Mail { body_id, .. } = body.reference else {
                panic!("{:?} is not mail", body.reference);
            };
            let moved = store.bodies.complete_move(body.reference, &format!("moved/{body_id}")).await;
            assert!(moved.expect("the move is answered"));
        }

        assert_eq!(headers(MailUids::ALL).await, expected);
    }

    async fn changes_are_read_step_by_step_and_lead_to_the_same_mailbox(store) {
        let mailbox = TestMailbox::create(&store).await;
        let start = mailbox.usage().await.change_sequence;
        let mut messages = Vec::new();
        for number in 0..10 {
            messages.push(mailbox.add_one(&format!("Message {number}")).await.id);
        }

        mailbox.move_to(&messages[..3], MailFolderRole::Archive).await;
        mailbox.delete(&messages[3..6]).await;
        mailbox.update(&messages[6..8], MailUpdate { set: MailFlags::FLAGGED, ..MailUpdate::default() }).await;
        let (mut since, mut seen, mut removed) = (start, Vec::new(), Vec::new());
        for _ in 0..100 {
            let step = changes(&mailbox, since, 2).await;
            assert!(!step.needs_resync && step.messages.len() <= 2 && step.removals.len() <= 2, "{step:?}");
            seen.extend(step.messages);
            removed.extend(step.removals);
            assert!(step.next_since > since || !step.has_more);
            since = step.next_since;
            if !step.has_more {
                break;
            }
        }

        assert_eq!(since, mailbox.usage().await.change_sequence);
        let kept = messages[..3].iter().chain(&messages[6..]).copied();
        assert_eq!(sorted(seen.iter().map(|message| message.id)), sorted(kept));
        for message in &seen {
            assert_eq!(mailbox.existing(message.id).await.as_ref(), Some(message));
        }

        let gone = removed.iter().filter(|removal| !removal.was_moved).map(|removal| removal.message_id);
        assert_eq!(sorted(gone), sorted(messages[3..6].to_vec()));
        assert_eq!(removed.iter().filter(|removal| removal.was_moved).count(), 3);
    }

    async fn changes_name_the_folders_that_changed(store) {
        let mailbox = TestMailbox::create(&store).await;
        let start = mailbox.usage().await.change_sequence;
        assert_eq!(changes(&mailbox, start, 10).await, MailChanges { next_since: start, ..MailChanges::default() });
        let message = mailbox.add_one("Hello").await;
        mailbox.move_to(&[message.id], MailFolderRole::Archive).await;
        let changed = changes(&mailbox, start, 10).await;
        let roles: Vec<MailFolderRole> = changed.folders.iter().map(|folder| folder.role).collect();
        assert_eq!(roles, [MailFolderRole::Inbox, MailFolderRole::Archive]);
        assert_eq!(changed.folders[1], mailbox.folder(MailFolderRole::Archive).await);

        for unknown in [start + 100, -1] {
            let refused = changes(&mailbox, unknown, 10).await;
            assert!(refused.needs_resync && refused.messages.is_empty(), "{unknown}");
            assert_eq!(refused.next_since, mailbox.usage().await.change_sequence);
        }

        let missing = TestMailbox { store: &store, id: ids::new_id() };
        assert_eq!(changes(&missing, 0, 10).await, MailChanges::default());
    }

    async fn people_written_to_become_contacts(store) {
        let mailbox = TestMailbox::create(&store).await;
        let write_to = async |people: &[(&str, Option<&str>)]| {
            store.clock.advance(MINUTE);
            let contact = |(address, name): &(&str, Option<&str>)| MailContact {
                address: (*address).to_owned(),
                name: name.map(str::to_owned),
            };
            let written_to = people.iter().map(contact).collect();
            mailbox.add(NewMailMessage { written_to, ..mailbox.message("Hello") }).await;
        };
        write_to(&[("Bob@Example.org", Some("Bob Builder")), ("bob@example.org", None)]).await;
        write_to(&[("carol@example.net", None), ("bob@example.org", None)]).await;
        write_to(&[("dave_x@example.com", Some("Dave"))]).await;
        let too_long = format!("{}@example.org", "x".repeat(320));
        write_to(&[(too_long.as_str(), None)]).await;
        let find = async |part, limit| -> Vec<String> {
            let contacts = store.mail.find_contacts(mailbox.id, part, limit).await.expect("readable");
            contacts.into_iter().map(|contact| contact.address).collect()
        };
        let (bob, carol, dave) = ("bob@example.org", "carol@example.net", "dave_x@example.com");
        for (part, limit, expected) in [
            ("", 10, vec![bob, dave, carol]),
            ("", 2, vec![bob, dave]),
            ("EXAMPLE.net", 10, vec![carol]),
            ("builder", 10, vec![bob]),
            ("_", 10, vec![dave]),
            ("%", 10, vec![]),
            ("nobody", 10, vec![]),
            ("a\0b", 10, vec![]),
        ] {
            assert_eq!(find(part, limit).await, expected, "{part}");
        }

        let named = store.mail.find_contacts(mailbox.id, "bob", 1).await.expect("readable");
        assert_eq!(named, [MailContact { address: bob.to_owned(), name: Some("Bob Builder".to_owned()) }]);
        let asked = ["BOB@example.org", "new@example.org", "New@example.org"].map(str::to_owned);
        let unknown = store.mail.unknown_contacts(mailbox.id, &asked).await.expect("readable");
        assert_eq!(unknown, ["new@example.org"]);
    }

    async fn an_old_message_does_not_make_a_contact_look_forgotten(store) {
        let mailbox = TestMailbox::create(&store).await;
        for (address, days_ago) in [("new@x.org", 0), ("new@x.org", 1000), ("old@x.org", 10), ("old@x.org", 20)] {
            let written_to = vec![MailContact { address: address.to_owned(), name: None }];
            let message = new_message(mailbox.id, "Hello", START - days_ago * DAY);
            mailbox.add(NewMailMessage { written_to, ..message }).await;
        }

        let contacts = store.mail.find_contacts(mailbox.id, "", 10).await.expect("readable");
        let addresses: Vec<_> = contacts.into_iter().map(|contact| contact.address).collect();
        assert_eq!(addresses, ["new@x.org", "old@x.org"]);
    }

    async fn a_large_body_and_a_far_date_are_read_back(store) {
        let mailbox = TestMailbox::create(&store).await;
        let raw = store.raw(3_000_000);
        let old = new_message(mailbox.id, "Imported", START - 4000 * DAY);
        let message = mailbox.add(NewMailMessage { raw: raw.clone(), size: raw.len() as i64, ..old }).await;
        assert_eq!(message.received_at, START - 4000 * DAY);
        let body = store.mail.body(mailbox.id, message.id).await.expect("readable").expect("the body is kept");
        assert_eq!((body.size, body.id), (3_000_000, message.id));
        assert_eq!(mailbox.body(message.id).await, Some(StoredBody::Inline(raw)));
    }
}
