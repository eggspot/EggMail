use bytes::Bytes;
use eggmail_core::ids;
use eggmail_storage::StorageErrorKind;
use eggmail_storage::records::{
    MailChangedMessage, MailContact, MailDestination, MailDuplicateRule, MailFlags, MailFolder, MailFolderEmptied,
    MailFolderResult, MailFolderRole, MailMessage, MailMessageKind, MailRemoval, MailStoreResult, MailUpdate,
    MailUpdateRefusal, MailUpdateResult, MailboxUsage, NewMailMessage, StoredBody, TenantMailUsage,
};
use eggmail_storage::rules::search_terms;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::harness::{HOUR, MINUTE, TENANT_A, TENANT_B, TestStore, only, sorted, together};

const RAW: &[u8] = b"Subject: Hello\r\n\r\nHello there.\r\n";

pub(crate) struct TestMailbox<'a> {
    pub(crate) store: &'a TestStore,
    pub(crate) id: Uuid,
}

pub(crate) fn new_message(mailbox_id: Uuid, subject: &str, received_at: OffsetDateTime) -> NewMailMessage {
    NewMailMessage {
        id: ids::new_id_at(received_at),
        tenant_id: TENANT_A,
        mailbox_id,
        destination: MailDestination::Role(MailFolderRole::Inbox),
        kind: MailMessageKind::Received,
        received_at,
        sent_at: None,
        message_id_header: None,
        in_reply_to: None,
        references: Vec::new(),
        subject: Some(subject.to_owned()),
        from_name: Some("Alice".to_owned()),
        from_address: Some("alice@example.org".to_owned()),
        addresses_json: r#"{"to":["anna@example.com"]}"#.to_owned(),
        snippet: "Hello there.".to_owned(),
        flags: MailFlags::NONE,
        keywords: Vec::new(),
        attachment_count: 0,
        structure_json: "{}".to_owned(),
        verdict_json: None,
        outbound_message_id: None,
        delivery_json: None,
        raw: Bytes::from_static(RAW),
        object_key: None,
        size: RAW.len() as i64,
        digest: vec![1; 32],
        search_terms: search_terms::of([subject, "alice@example.org"]),
        quota_bytes: None,
        duplicate_rule: MailDuplicateRule::KeepBoth,
        written_to: Vec::new(),
    }
}

impl<'a> TestMailbox<'a> {
    pub(crate) async fn create(store: &'a TestStore) -> Self {
        let id = ids::new_id();
        store.mail.ensure_mailbox(TENANT_A, id, store.now()).await.expect("the mailbox is created");
        Self { store, id }
    }

    pub(crate) fn message(&self, subject: &str) -> NewMailMessage {
        new_message(self.id, subject, self.store.now())
    }

    pub(crate) async fn try_add(&self, message: NewMailMessage) -> MailStoreResult {
        only(self.store.mail.add(vec![message]).await.expect("the message is answered"))
    }

    pub(crate) async fn add(&self, message: NewMailMessage) -> MailMessage {
        match self.try_add(message).await {
            MailStoreResult::Stored(message) => *message,
            other => panic!("the message is not stored: {other:?}"),
        }
    }

    pub(crate) async fn add_one(&self, subject: &str) -> MailMessage {
        self.add(self.message(subject)).await
    }

    pub(crate) async fn folders(&self) -> Vec<MailFolder> {
        self.store.mail.folders(self.id).await.expect("the folders are readable")
    }

    pub(crate) async fn folder(&self, role: MailFolderRole) -> MailFolder {
        only(self.folders().await.into_iter().filter(|folder| folder.role == role).collect())
    }

    async fn folder_named(&self, name: &str) -> Option<MailFolder> {
        self.folders().await.into_iter().find(|folder| folder.name == name)
    }

    pub(crate) async fn existing(&self, id: Uuid) -> Option<MailMessage> {
        self.store.mail.message(self.id, id).await.expect("the message is readable")
    }

    pub(crate) async fn body(&self, id: Uuid) -> Option<StoredBody> {
        self.store.mail.body(self.id, id).await.expect("the body is readable").map(|body| body.content)
    }

    pub(crate) async fn update(&self, ids: &[Uuid], update: MailUpdate) -> MailUpdateResult {
        self.store.mail.update(self.id, ids, update, self.store.now()).await.expect("the update is answered")
    }

    pub(crate) async fn move_to(&self, ids: &[Uuid], role: MailFolderRole) -> Vec<MailChangedMessage> {
        let move_to_folder_id = Some(self.folder(role).await.id);
        self.update(ids, MailUpdate { move_to_folder_id, ..MailUpdate::default() }).await.changed
    }

    pub(crate) async fn delete(&self, ids: &[Uuid]) -> Vec<MailRemoval> {
        self.store.mail.delete(self.id, ids, self.store.now()).await.expect("the messages are deleted")
    }

    pub(crate) async fn usage(&self) -> MailboxUsage {
        only(self.store.mail.usage(&[self.id]).await.expect("the usage is readable"))
    }

    pub(crate) async fn create_folder(&self, name: &str) -> MailFolderResult {
        self.store.mail.create_folder(self.id, name, self.store.now()).await.expect("the folder is answered")
    }

    async fn add_folder(&self, name: &str) -> MailFolder {
        match self.create_folder(name).await {
            MailFolderResult::Done(folder) => folder,
            other => panic!("the folder {name} is not created: {other:?}"),
        }
    }

    async fn rename_folder(&self, id: Uuid, name: &str) -> MailFolderResult {
        self.store.mail.rename_folder(self.id, id, name).await.expect("the folder is answered")
    }

    async fn delete_folder(&self, id: Uuid) -> MailFolderResult {
        self.store.mail.delete_folder(self.id, id, self.store.now()).await.expect("the folder is answered")
    }

    async fn counts(&self, role: MailFolderRole) -> (i64, i64) {
        let folder = self.folder(role).await;
        (folder.message_count, folder.unseen_count)
    }
}

fn names(folders: &[MailFolder]) -> Vec<&str> {
    folders.iter().map(|folder| folder.name.as_str()).collect()
}

on_every_store! {
    async fn a_new_mailbox_has_its_standard_folders(store) {
        let mailbox = TestMailbox::create(&store).await;
        store.mail.ensure_mailbox(TENANT_A, mailbox.id, store.now()).await.expect("nothing changes");
        let folders = mailbox.folders().await;
        assert_eq!(names(&folders), ["INBOX", "Sent", "Drafts", "Archive", "Spam", "Trash"]);
        for folder in &folders {
            assert_eq!((folder.uid_next, folder.message_count, folder.unseen_count), (1, 0, 0), "{}", folder.name);
            assert!(folder.is_subscribed && folder.uid_validity > 0, "{}", folder.name);
        }

        let expected = MailboxUsage { mailbox_id: mailbox.id, used_bytes: 0, message_count: 0, change_sequence: 6 };
        assert_eq!(mailbox.usage().await, expected);
        assert!(store.mail.folders(ids::new_id()).await.expect("readable").is_empty());
        assert!(store.mail.usage(&[ids::new_id()]).await.expect("readable").is_empty());
    }

    async fn a_message_is_read_back_as_it_was_stored(store) {
        let mailbox = TestMailbox::create(&store).await;
        let outbound_message_id = Some(ids::new_id());
        let new = NewMailMessage {
            kind: MailMessageKind::Sent,
            sent_at: Some(store.now() - MINUTE),
            message_id_header: Some("<1@example.org>".to_owned()),
            in_reply_to: Some("<0@example.org>".to_owned()),
            references: vec!["<a@example.org>".to_owned(), "<0@example.org>".to_owned()],
            subject: Some("Xin chào 👋".to_owned()),
            from_name: Some("Älice".to_owned()),
            from_address: Some("Alice@Example.ORG".to_owned()),
            flags: MailFlags::FLAGGED | MailFlags::ANSWERED,
            keywords: vec!["Work".to_owned(), "later".to_owned(), "work".to_owned()],
            attachment_count: 2,
            structure_json: r#"{"parts":[]}"#.to_owned(),
            verdict_json: Some(r#"{"spf":"pass"}"#.to_owned()),
            outbound_message_id,
            delivery_json: Some(r#"{"state":"queued"}"#.to_owned()),
            ..mailbox.message("replaced")
        };
        let stored = mailbox.add(new.clone()).await;
        let inbox = mailbox.folder(MailFolderRole::Inbox).await;
        let expected = MailMessage {
            mailbox_id: mailbox.id,
            id: new.id,
            thread_id: new.id,
            folder_id: inbox.id,
            uid: 1,
            change_sequence: 7,
            added_sequence: 7,
            kind: MailMessageKind::Sent,
            received_at: store.now(),
            sent_at: new.sent_at,
            message_id_header: new.message_id_header,
            in_reply_to: new.in_reply_to,
            reference_ids: Some("<a@example.org> <0@example.org>".to_owned()),
            subject: new.subject,
            from_name: new.from_name,
            from_address: Some("alice@example.org".to_owned()),
            addresses_json: new.addresses_json,
            snippet: new.snippet,
            size: RAW.len() as i64,
            flags: new.flags,
            keywords: "later work".to_owned(),
            attachment_count: 2,
            structure_json: new.structure_json,
            verdict_json: new.verdict_json,
            outbound_message_id,
            delivery_json: new.delivery_json,
        };
        assert_eq!(stored, expected);
        assert_eq!(mailbox.existing(new.id).await, Some(expected));
        assert_eq!(mailbox.body(new.id).await, Some(StoredBody::Inline(Bytes::from_static(RAW))));
        assert_eq!((inbox.uid_next, inbox.message_count, inbox.unseen_count), (2, 1, 1));
        let usage = mailbox.usage().await;
        assert_eq!((usage.used_bytes, usage.message_count, usage.change_sequence), (RAW.len() as i64, 1, 7));

        let other = TestMailbox::create(&store).await;
        assert_eq!(other.existing(new.id).await, None);
        assert_eq!(other.body(new.id).await, None);
    }

    async fn one_call_stores_messages_of_several_mailboxes_in_their_order(store) {
        let (first, second) = (ids::new_id(), ids::new_id());
        let messages: Vec<NewMailMessage> = [(first, "a"), (second, "b"), (first, "c"), (second, "d"), (first, "e")]
            .into_iter()
            .map(|(mailbox_id, subject)| new_message(mailbox_id, subject, store.now()))
            .collect();
        let results = store.mail.add(messages).await.expect("the messages are stored");
        let stored: Vec<(Uuid, i64, Option<String>)> = results
            .into_iter()
            .map(|result| match result {
                MailStoreResult::Stored(message) => (message.mailbox_id, message.uid, message.subject),
                other => panic!("a message is not stored: {other:?}"),
            })
            .collect();
        let expected = [(first, 1, "a"), (second, 1, "b"), (first, 2, "c"), (second, 2, "d"), (first, 3, "e")];
        assert_eq!(stored, expected.map(|(mailbox_id, uid, subject)| (mailbox_id, uid, Some(subject.to_owned()))));
    }

    async fn messages_added_at_the_same_time_get_their_own_uids(store) {
        let mailbox = TestMailbox::create(&store).await;
        let subjects: Vec<String> = (0..24).map(|number| format!("message {number}")).collect();
        let added = together(subjects.iter().map(|subject| mailbox.add_one(subject))).await;
        assert_eq!(sorted(added.iter().map(|message| message.uid)), (1..=24).collect::<Vec<i64>>());
        assert_eq!(sorted(added.iter().map(|message| message.change_sequence)), (7..=30).collect::<Vec<i64>>());
        assert_eq!(mailbox.counts(MailFolderRole::Inbox).await, (24, 24));
        assert_eq!(mailbox.usage().await.message_count, 24);
    }

    async fn a_message_goes_to_an_existing_folder_with_a_version_7_id(store) {
        let mailbox = TestMailbox::create(&store).await;
        let own = mailbox.add_folder("Projects").await;
        let foreign = TestMailbox::create(&store).await.folder(MailFolderRole::Inbox).await;
        let to = |id| NewMailMessage { destination: MailDestination::Folder(id), ..mailbox.message("Hello") };
        assert_eq!(mailbox.add(to(own.id)).await.folder_id, own.id);
        for id in [foreign.id, ids::new_id()] {
            assert_eq!(mailbox.try_add(to(id)).await, MailStoreResult::FolderNotFound);
        }

        let unordered = NewMailMessage { id: Uuid::from_u128(4 << 76), ..mailbox.message("Hello") };
        let refused = store.mail.add(vec![unordered]).await.expect_err("the id has another version");
        assert_eq!(refused.kind(), StorageErrorKind::InvalidInput);
        assert_eq!(mailbox.usage().await.message_count, 1);
    }

    async fn a_message_over_the_quota_is_refused_without_a_trace(store) {
        let mailbox = TestMailbox::create(&store).await;
        let sized = |size, quota| NewMailMessage { size, quota_bytes: quota, ..mailbox.message("Hello") };
        for (size, quota, is_stored) in [
            (600, Some(1000), true),
            (401, Some(1000), false),
            (400, Some(1000), true),
            (1, Some(1000), false),
            (0, Some(1000), true),
            (5000, None, true),
            (1, Some(1000), false),
        ] {
            let before = mailbox.usage().await;
            let result = mailbox.try_add(sized(size, quota)).await;
            assert_eq!(matches!(result, MailStoreResult::Stored(_)), is_stored, "{size} of {quota:?}");
            if !is_stored {
                assert_eq!(result, MailStoreResult::OverQuota);
                assert_eq!(mailbox.usage().await, before);
            }
        }

        assert_eq!(mailbox.usage().await.used_bytes, 6000);
    }

    async fn messages_of_a_mailbox_are_known_by_their_id_and_size(store) {
        let mailbox = TestMailbox::create(&store).await;
        let other = TestMailbox::create(&store).await;
        for (mailbox, id, size) in [(&mailbox, "<1@x>", 10), (&mailbox, "<2@x>", 20), (&other, "<3@x>", 30)] {
            let message = mailbox.message("Hello");
            mailbox.add(NewMailMessage { message_id_header: Some(id.to_owned()), size, ..message }).await;
        }

        let of = |messages: &[(&str, i64)]| -> Vec<(String, i64)> {
            messages.iter().map(|(id, size)| ((*id).to_owned(), *size)).collect()
        };
        let asked = of(&[("<1@x>", 10), ("<2@x>", 21), ("<3@x>", 30), ("<4@x>", 10), ("", 10)]);
        let known = store.mail.known_messages(mailbox.id, &asked).await.expect("readable");
        assert_eq!(known.into_iter().collect::<Vec<_>>(), of(&[("<1@x>", 10)]));
        assert!(store.mail.known_messages(mailbox.id, &[]).await.expect("readable").is_empty());
        let too_many = vec![("<1@x>".to_owned(), 10); 1001];
        let refused = store.mail.known_messages(mailbox.id, &too_many).await.expect_err("too many messages");
        assert_eq!(refused.kind(), StorageErrorKind::InvalidInput);
    }

    async fn a_duplicate_is_recognized_by_the_rule_of_the_message(store) {
        let mailbox = TestMailbox::create(&store).await;
        let with = |header: Option<&str>, digest: u8, role, duplicate_rule| NewMailMessage {
            message_id_header: header.map(str::to_owned),
            digest: vec![digest; 32],
            destination: MailDestination::Role(role),
            duplicate_rule,
            ..mailbox.message("Hello")
        };
        let (inbox, archive) = (MailFolderRole::Inbox, MailFolderRole::Archive);
        let original = mailbox.add(with(Some("<1@x>"), 1, inbox, MailDuplicateRule::KeepBoth)).await;
        for (header, digest, role, rule, is_duplicate) in [
            (Some("<1@x>"), 2, inbox, MailDuplicateRule::SameIdInFolder, true),
            (Some("<1@x>"), 3, archive, MailDuplicateRule::SameIdInFolder, false),
            (Some("<2@x>"), 1, inbox, MailDuplicateRule::SameIdInFolder, false),
            (None, 1, inbox, MailDuplicateRule::SameIdInFolder, false),
            (Some("<1@x>"), 1, archive, MailDuplicateRule::SameMessageInMailbox, true),
            (Some("<1@x>"), 9, inbox, MailDuplicateRule::SameMessageInMailbox, false),
            (Some("<1@x>"), 1, inbox, MailDuplicateRule::KeepBoth, false),
        ] {
            store.clock.advance(MINUTE);
            let result = mailbox.try_add(with(header, digest, role, rule)).await;
            match result {
                MailStoreResult::Duplicate(found) => {
                    assert!(is_duplicate, "{header:?} {digest} {role:?} {rule:?}");
                    assert_eq!(found.id, original.id);
                }
                other => assert!(!is_duplicate, "{header:?} {digest} {role:?} {rule:?}: {other:?}"),
            }
        }
    }

    async fn a_reply_joins_the_thread_of_the_message_it_answers(store) {
        let mailbox = TestMailbox::create(&store).await;
        let message = |own: &str, reply_to: Option<&str>, references: &[&str]| NewMailMessage {
            message_id_header: Some(own.to_owned()),
            in_reply_to: reply_to.map(str::to_owned),
            references: references.iter().map(|id| (*id).to_owned()).collect(),
            ..mailbox.message("Plans")
        };
        let first = mailbox.add(message("<1@x>", None, &[])).await;
        let other = mailbox.add(message("<2@x>", None, &[])).await;
        for (own, reply_to, references, expected) in [
            ("<3@x>", Some("<1@x>"), vec!["<2@x>"], first.thread_id),
            ("<4@x>", Some("<unknown@x>"), vec!["<2@x>", "<unknown@x>"], other.thread_id),
            ("<5@x>", None, vec!["<1@x>", "<2@x>"], other.thread_id),
            ("<6@x>", Some("<3@x>"), vec![], first.thread_id),
        ] {
            assert_eq!(mailbox.add(message(own, reply_to, &references)).await.thread_id, expected, "{own}");
        }

        let alone = mailbox.add(message("<7@x>", Some("<nobody@x>"), &["<nothing@x>"])).await;
        assert_eq!(alone.thread_id, alone.id);
        let elsewhere = TestMailbox::create(&store).await;
        let foreign = NewMailMessage { mailbox_id: elsewhere.id, ..message("<8@x>", Some("<1@x>"), &[]) };
        assert_eq!(elsewhere.add(foreign.clone()).await.thread_id, foreign.id);
    }

    async fn a_saved_draft_replaces_the_one_before(store) {
        let mailbox = TestMailbox::create(&store).await;
        let draft = |subject: &str, size| NewMailMessage {
            destination: MailDestination::Role(MailFolderRole::Drafts),
            kind: MailMessageKind::Draft,
            flags: MailFlags::DRAFT | MailFlags::SEEN,
            size,
            quota_bytes: Some(1000),
            ..mailbox.message(subject)
        };
        let save = async |previous, draft| {
            store.mail.replace_draft(previous, draft, store.now()).await.expect("the draft is answered")
        };
        let first = draft("First", 900);
        assert!(matches!(save(None, first.clone()).await, MailStoreResult::Stored(_)));
        assert_eq!(save(None, draft("Extra", 900)).await, MailStoreResult::OverQuota);
        let second = draft("Second", 950);
        assert!(matches!(save(Some(first.id), second.clone()).await, MailStoreResult::Stored(_)));
        assert_eq!(mailbox.existing(first.id).await, None);
        assert_eq!(save(Some(second.id), draft("Too big", 1001)).await, MailStoreResult::OverQuota);
        assert!(mailbox.existing(second.id).await.is_some());
        assert_eq!(mailbox.counts(MailFolderRole::Drafts).await, (1, 0));
        assert_eq!(mailbox.usage().await.used_bytes, 950);

        let received = mailbox.add(NewMailMessage { size: 0, ..mailbox.message("Received") }).await;
        assert!(matches!(save(Some(received.id), draft("Third", 10)).await, MailStoreResult::Stored(_)));
        assert!(mailbox.existing(received.id).await.is_some());
    }

    async fn flags_and_keywords_change_only_when_they_differ(store) {
        let mailbox = TestMailbox::create(&store).await;
        let message = mailbox.add_one("Hello").await;
        let set = |set| MailUpdate { set, ..MailUpdate::default() };
        let changed = only(mailbox.update(&[message.id], set(MailFlags::SEEN)).await.changed);
        let expected = MailMessage { flags: MailFlags::SEEN, change_sequence: 8, ..message.clone() };
        let previous = (changed.previous_folder_id, changed.previous_uid);
        assert_eq!((&changed.message, previous), (&expected, (message.folder_id, 1)));
        assert_eq!(mailbox.existing(message.id).await, Some(expected));
        assert_eq!(mailbox.counts(MailFolderRole::Inbox).await, (1, 0));
        assert_eq!(mailbox.update(&[message.id], set(MailFlags::SEEN)).await, MailUpdateResult::default());
        assert_eq!(mailbox.usage().await.change_sequence, 8);

        let keywords = |add: &[&str], remove: &[&str]| MailUpdate {
            clear: MailFlags::SEEN,
            add_keywords: add.iter().map(|keyword| (*keyword).to_owned()).collect(),
            remove_keywords: remove.iter().map(|keyword| (*keyword).to_owned()).collect(),
            ..MailUpdate::default()
        };
        for (add, remove, expected) in [
            (vec!["Urgent", "work"], vec![], "urgent work"),
            (vec!["home"], vec!["WORK"], "home urgent"),
            (vec!["two words", ""], vec!["urgent", "missing"], "home"),
            (vec![], vec!["home"], ""),
        ] {
            let result = mailbox.update(&[message.id], keywords(&add, &remove)).await;
            assert_eq!(only(result.changed).message.keywords, expected);
        }

        assert_eq!(mailbox.counts(MailFolderRole::Inbox).await, (1, 1));
    }

    async fn a_change_made_since_is_not_overwritten(store) {
        let mailbox = TestMailbox::create(&store).await;
        let (first, second) = (mailbox.add_one("First").await, mailbox.add_one("Second").await);
        let update = MailUpdate {
            set: MailFlags::FLAGGED,
            unchanged_since: Some(first.change_sequence),
            ..MailUpdate::default()
        };
        let result = mailbox.update(&[first.id, second.id, ids::new_id()], update).await;
        assert_eq!(only(result.changed).message.id, first.id);
        assert_eq!((result.skipped_as_modified, result.refusal), (vec![second.id], None));
    }

    async fn a_moved_message_gets_a_new_uid_and_leaves_a_removal(store) {
        let mailbox = TestMailbox::create(&store).await;
        let (first, second) = (mailbox.add_one("First").await, mailbox.add_one("Second").await);
        let inbox = mailbox.folder(MailFolderRole::Inbox).await;
        assert!(mailbox.move_to(&[first.id], MailFolderRole::Inbox).await.is_empty());

        let moved = only(mailbox.move_to(&[second.id], MailFolderRole::Archive).await);
        let archive = mailbox.folder(MailFolderRole::Archive).await;
        assert_eq!((moved.previous_folder_id, moved.previous_uid), (inbox.id, 2));
        let expected = MailMessage {
            folder_id: archive.id,
            uid: 1,
            change_sequence: 9,
            added_sequence: 9,
            ..second.clone()
        };
        assert_eq!(moved.message, expected);
        assert_eq!(mailbox.counts(MailFolderRole::Inbox).await, (1, 1));
        assert_eq!(mailbox.counts(MailFolderRole::Archive).await, (1, 1));
        let removed = store.mail.removed_uids(mailbox.id, inbox.id, 8).await.expect("readable");
        assert_eq!(removed, Some(vec![2]));

        let back = only(mailbox.move_to(&[second.id], MailFolderRole::Inbox).await);
        assert_eq!(back.message.uid, 3);
        assert_eq!(mailbox.usage().await.message_count, 2);
    }

    async fn a_change_names_an_existing_folder_and_mailbox(store) {
        let mailbox = TestMailbox::create(&store).await;
        let message = mailbox.add_one("Hello").await;
        let nowhere = MailUpdate { move_to_folder_id: Some(ids::new_id()), ..MailUpdate::default() };
        let result = mailbox.update(&[message.id], nowhere).await;
        assert_eq!(result.refusal, Some(MailUpdateRefusal::FolderNotFound));

        let unknown = TestMailbox { store: &store, id: ids::new_id() };
        let flagged = MailUpdate { set: MailFlags::FLAGGED, ..MailUpdate::default() };
        assert_eq!(unknown.update(&[message.id], flagged).await, MailUpdateResult::default());
        assert!(unknown.delete(&[message.id]).await.is_empty());
        let copied = store.mail.copy(unknown.id, &[message.id], message.folder_id, None, store.now()).await;
        assert_eq!(copied.expect("answered").refusal, Some(MailUpdateRefusal::FolderNotFound));
        assert_eq!(mailbox.existing(message.id).await, Some(message));

        let too_many: Vec<Uuid> = (0..1001).map(|_| ids::new_id()).collect();
        let refused = store.mail.delete(mailbox.id, &too_many, store.now()).await.expect_err("the batch is too big");
        assert_eq!(refused.kind(), StorageErrorKind::InvalidInput);
    }

    async fn a_copy_shares_the_body_until_the_last_one_is_deleted(store) {
        let mailbox = TestMailbox::create(&store).await;
        let new = NewMailMessage {
            outbound_message_id: Some(ids::new_id()),
            flags: MailFlags::SEEN,
            keywords: vec!["work".to_owned()],
            ..mailbox.message("Shared")
        };
        let source = mailbox.add(new).await;
        let archive = mailbox.folder(MailFolderRole::Archive).await;
        let copy_with = async |quota| {
            store.mail.copy(mailbox.id, &[source.id], archive.id, quota, store.now()).await.expect("answered")
        };
        let refused = copy_with(Some(2 * source.size - 1)).await;
        assert_eq!(refused.refusal, Some(MailUpdateRefusal::OverQuota));

        let copied = only(copy_with(Some(2 * source.size)).await.changed);
        let copy = copied.message;
        assert_eq!((copied.previous_folder_id, copied.previous_uid), (source.folder_id, source.uid));
        assert_ne!(copy.id, source.id);
        assert_eq!((copy.folder_id, copy.uid, copy.outbound_message_id), (archive.id, 1, None));
        assert_eq!((copy.thread_id, copy.flags, &copy.keywords), (source.thread_id, source.flags, &source.keywords));
        assert_eq!(store.rows_in("mail_body").await, 1);
        assert_eq!(mailbox.usage().await.used_bytes, 2 * source.size);
        let of_the_tenant = store.mail.usage_of_tenants(&[TENANT_A, TENANT_B]).await.expect("the usage is readable");
        let expected = TenantMailUsage { tenant_id: TENANT_A, used_bytes: 2 * source.size, message_count: 2 };
        assert_eq!(of_the_tenant, [expected]);

        mailbox.delete(&[source.id]).await;
        assert_eq!(mailbox.body(source.id).await, None);
        assert_eq!(mailbox.body(copy.id).await, Some(StoredBody::Inline(Bytes::from_static(RAW))));
        mailbox.delete(&[copy.id]).await;
        for table in ["mail_body", "mail_message", "mail_search", "mail_folder_thread"] {
            assert_eq!(store.rows_in(table).await, 0, "{table}");
        }

        assert_eq!(mailbox.usage().await.used_bytes, 0);
    }

    async fn deleted_messages_leave_removals_and_free_their_space(store) {
        let mailbox = TestMailbox::create(&store).await;
        let (first, second) = (mailbox.add_one("First").await, mailbox.add_one("Second").await);
        let removals = mailbox.delete(&[first.id, second.id, ids::new_id()]).await;
        let mut found: Vec<(Uuid, i64, bool)> =
            removals.iter().map(|removal| (removal.message_id, removal.uid, removal.was_moved)).collect();
        found.sort_by_key(|(_, uid, _)| *uid);
        assert_eq!(found, [(first.id, 1, false), (second.id, 2, false)]);
        assert_eq!(sorted(removals.iter().map(|removal| removal.change_sequence)), [9, 10]);
        assert!(mailbox.delete(&[first.id]).await.is_empty());
        let usage = mailbox.usage().await;
        assert_eq!((usage.used_bytes, usage.message_count, usage.change_sequence), (0, 0, 10));
        assert_eq!(mailbox.add_one("Third").await.uid, 3);
    }

    async fn folder_names_are_checked_and_unique_in_any_case(store) {
        let mailbox = TestMailbox::create(&store).await;
        let projects = mailbox.add_folder(" Projects / Ünited ").await;
        assert_eq!((projects.name.as_str(), projects.role), ("Projects/Ünited", MailFolderRole::None));
        for taken in ["projects/üNITED", "inbox", "SENT"] {
            assert_eq!(mailbox.create_folder(taken).await, MailFolderResult::NameTaken, "{taken}");
        }

        let too_long = "x".repeat(256);
        for invalid in ["", "  ", "a//b", "/a", "a/", "a/ /b", "line\nbreak", too_long.as_str()] {
            let refused = store.mail.create_folder(mailbox.id, invalid, store.now()).await;
            assert_eq!(refused.expect_err("the name is invalid").kind(), StorageErrorKind::InvalidInput, "{invalid}");
        }

        mailbox.add_folder(&"x".repeat(255)).await;
        let unknown = store.mail.create_folder(ids::new_id(), "Notes", store.now()).await.expect("answered");
        assert_eq!(unknown, MailFolderResult::NotFound);
    }

    async fn a_renamed_folder_takes_the_folders_below_it_along(store) {
        let mailbox = TestMailbox::create(&store).await;
        let work = mailbox.add_folder("Work").await;
        for name in ["Work/Old", "Work/Old/2025", "Workshop", "Home"] {
            mailbox.add_folder(name).await;
        }

        let inbox = mailbox.folder(MailFolderRole::Inbox).await;
        for (id, name, expected) in [
            (inbox.id, "Mine", MailFolderResult::Protected),
            (work.id, "home", MailFolderResult::NameTaken),
            (work.id, "Work/Old/Below", MailFolderResult::NameTaken),
            (ids::new_id(), "New", MailFolderResult::NotFound),
        ] {
            assert_eq!(mailbox.rename_folder(id, name).await, expected, "{name}");
        }

        let MailFolderResult::Done(renamed) = mailbox.rename_folder(work.id, "Büro").await else {
            panic!("the folder is not renamed");
        };
        assert_eq!((renamed.id, renamed.name.as_str(), renamed.uid_validity), (work.id, "Büro", work.uid_validity));
        assert!(renamed.change_sequence > work.change_sequence);
        let folders = mailbox.folders().await;
        assert_eq!(names(&folders[6..]), ["Büro", "Büro/Old", "Büro/Old/2025", "Home", "Workshop"]);
        assert!(matches!(mailbox.rename_folder(work.id, "BÜRO").await, MailFolderResult::Done(_)));
    }

    async fn a_folder_is_hidden_from_mail_clients_when_nobody_subscribes_to_it(store) {
        let mailbox = TestMailbox::create(&store).await;
        let folder = mailbox.add_folder("Lists").await;
        let subscribe = async |id, is_subscribed| {
            store.mail.set_folder_subscribed(mailbox.id, id, is_subscribed).await.expect("answered")
        };
        assert!(matches!(subscribe(folder.id, false).await, MailFolderResult::Done(changed) if !changed.is_subscribed));
        assert!(!mailbox.folder_named("Lists").await.expect("the folder exists").is_subscribed);
        assert_eq!(subscribe(ids::new_id(), true).await, MailFolderResult::NotFound);
    }

    async fn the_mail_of_a_deleted_folder_goes_to_the_trash(store) {
        let mailbox = TestMailbox::create(&store).await;
        let parent = mailbox.add_folder("Work").await;
        let below = mailbox.add_folder("Work/Old").await;
        let destination = MailDestination::Folder(below.id);
        let message = mailbox.add(NewMailMessage { destination, ..mailbox.message("Old plan") }).await;
        let inbox = mailbox.folder(MailFolderRole::Inbox).await;
        for protected in [parent.id, inbox.id] {
            assert_eq!(mailbox.delete_folder(protected).await, MailFolderResult::Protected);
        }

        assert!(matches!(mailbox.delete_folder(below.id).await, MailFolderResult::Done(_)));
        assert_eq!(mailbox.delete_folder(below.id).await, MailFolderResult::NotFound);
        assert!(matches!(mailbox.delete_folder(parent.id).await, MailFolderResult::Done(_)));
        assert_eq!(mailbox.folders().await.len(), 6);
        let trash = mailbox.folder(MailFolderRole::Trash).await;
        assert_eq!(mailbox.existing(message.id).await.expect("it is kept").folder_id, trash.id);

        store.clock.advance(HOUR);
        let again = mailbox.add_folder("Work").await;
        assert!(again.uid_validity > parent.uid_validity, "a new folder of the same name has its own uids");
    }

    async fn a_folder_is_emptied_up_to_the_limit_of_a_call(store) {
        let mailbox = TestMailbox::create(&store).await;
        let in_trash = |number: usize| NewMailMessage {
            destination: MailDestination::Role(MailFolderRole::Trash),
            ..mailbox.message(&format!("Old {number}"))
        };
        let kept = mailbox.add_one("Kept").await;
        store.mail.add((0..5).map(in_trash).collect()).await.expect("the messages are stored");
        let trash = mailbox.folder(MailFolderRole::Trash).await.id;
        let empty = async |folder, max| {
            let emptied = store.mail.empty_folder(mailbox.id, folder, max, store.now()).await;
            emptied.expect("the folder is emptied")
        };
        assert_eq!(empty(trash, 0).await, MailFolderEmptied { deleted: 0, has_more: true });
        assert_eq!(empty(ids::new_id(), 100).await, MailFolderEmptied { deleted: 0, has_more: false });
        assert_eq!(empty(trash, 100).await, MailFolderEmptied { deleted: 5, has_more: false });
        assert_eq!(mailbox.counts(MailFolderRole::Trash).await, (0, 0));
        assert_eq!(mailbox.existing(kept.id).await, Some(kept));
    }

    async fn a_mailbox_has_at_most_500_folders(store) {
        let mailbox = TestMailbox::create(&store).await;
        for number in 6..500 {
            mailbox.add_folder(&format!("Folder {number}")).await;
        }

        assert_eq!(mailbox.create_folder("One more").await, MailFolderResult::TooMany);
    }

    async fn texts_with_a_nul_are_stored_without_it(store) {
        let mailbox = TestMailbox::create(&store).await;
        let new = NewMailMessage {
            from_name: Some("a\0b".to_owned()),
            snippet: "c\0d".to_owned(),
            message_id_header: Some("x".repeat(999)),
            written_to: vec![MailContact { address: "e@example.org".to_owned(), name: Some("f\0g".to_owned()) }],
            ..mailbox.message("h\0i")
        };
        let stored = mailbox.add(new).await;
        assert_eq!(stored.subject.as_deref(), Some("h\u{fffd}i"));
        assert_eq!((stored.from_name.as_deref(), stored.snippet.as_str()), (Some("a\u{fffd}b"), "c\u{fffd}d"));
        assert_eq!(stored.message_id_header, None);
        assert_eq!(mailbox.existing(stored.id).await, Some(stored));
    }
}
