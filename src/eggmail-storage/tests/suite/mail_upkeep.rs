use std::slice;
use std::sync::Arc;

use eggmail_core::ids;
use eggmail_storage::records::{
    AgentActivity, MailApproval, MailApprovalState, MailContact, MailDestination, MailFlags, MailFolderRole,
    MailUpload, NewMailMessage,
};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::company::{mail_label, mail_rule, mail_template, mail_timer, mailbox_preference};
use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TestStore, only, together};
use crate::mail::{TestMailbox, new_message};

type DeliveryChange = Arc<dyn Fn(Option<&str>) -> String + Send + Sync>;

const MAIL_TABLES: [&str; 18] = [
    "mail_state",
    "mail_folder",
    "mail_folder_thread",
    "mail_body",
    "mail_message",
    "mail_search",
    "mail_removal",
    "mail_contact",
    "mail_upload",
    "mail_approval",
    "agent_activity",
    "mail_rule",
    "mailbox_preference",
    "auto_reply_sent",
    "mail_label",
    "mail_template",
    "mail_timer",
    "held_message",
];

pub(crate) async fn fill_personal_mail(store: &TestStore, mailbox: &TestMailbox<'_>) {
    let (mail, saved) = (&store.mail, "the choice is saved");
    mail.set_rule(&mail_rule(mailbox.id, "Rule", 1)).await.expect(saved);
    mail.set_preference(&mailbox_preference(mailbox.id)).await.expect(saved);
    mail.set_label(&mail_label(mailbox.id, "Money")).await.expect(saved);
    mail.set_template(&mail_template(mailbox.id)).await.expect(saved);
    let asked = mail.may_auto_reply(mailbox.id, "bob@example.org", store.now() - DAY, store.now()).await;
    assert!(asked.expect(saved));
    let waiting = mailbox.add_one("Waiting").await;
    mail.set_timers(&[mail_timer(mailbox.id, waiting.id, store.now() + DAY)]).await.expect(saved);
    mail.set_hold(mailbox.id, true).await.expect(saved);
    let kept = mailbox.add_one("Kept aside").await;
    mailbox.delete(&[kept.id]).await;
    mail.set_hold(mailbox.id, false).await.expect(saved);
}

pub(crate) fn upload(mailbox_id: Uuid, now: OffsetDateTime) -> MailUpload {
    MailUpload {
        mailbox_id,
        id: ids::new_id(),
        file_name: "bảng giá.pdf".to_owned(),
        content_type: "application/pdf".to_owned(),
        content: vec![0, 1, 2, 255],
        created_at: now,
        expires_at: now + DAY,
    }
}

pub(crate) fn approval(mailbox_id: Uuid, requested_at: OffsetDateTime) -> MailApproval {
    MailApproval {
        mailbox_id,
        id: ids::new_id(),
        draft_id: ids::new_id(),
        agent_connection_id: ids::new_id(),
        fingerprint: "agent\noffer".to_owned(),
        state: MailApprovalState::Waiting,
        requested_at,
        decided_by_user_id: None,
        decided_at: None,
    }
}

pub(crate) fn activity(agent_connection_id: Uuid, action: &str, at: OffsetDateTime) -> AgentActivity {
    AgentActivity {
        agent_connection_id,
        id: ids::new_id_at(at),
        mailbox_id: Some(ids::new_id()),
        at,
        action: action.to_owned(),
        detail: Some("To: bob@example.org".to_owned()),
        refused: false,
    }
}

async fn expired_rows(store: &TestStore) -> u64 {
    let reports = store.maintain().await;
    only(reports.into_iter().filter(|report| report.job == "mail.retention").collect()).rows
}

async fn decide(store: &TestStore, asked: &MailApproval, state: MailApprovalState) -> Option<MailApproval> {
    let decided = store.mail.decide_approval(asked.mailbox_id, asked.id, state, Uuid::from_u128(5), store.now()).await;
    decided.expect("the decision is answered")
}

on_every_store! {
    async fn an_upload_is_read_until_it_expires_or_is_deleted(store) {
        let mailbox = TestMailbox::create(&store).await;
        let file = upload(mailbox.id, store.now());
        store.mail.add_upload(file.clone()).await.expect("the upload is saved");
        let read = async |mailbox_id, now| store.mail.upload(mailbox_id, file.id, now).await.expect("readable");
        assert_eq!(read(mailbox.id, store.now()).await, Some(file.clone()));
        assert_eq!(read(ids::new_id(), store.now()).await, None);
        assert_eq!(read(mailbox.id, file.expires_at).await, None);
        for expected in [true, false] {
            let deleted = store.mail.delete_upload(mailbox.id, file.id).await;
            assert_eq!(deleted.expect("the deletion is answered"), expected);
        }

        store.mail.add_upload(upload(mailbox.id, store.now())).await.expect("the upload is saved");
        store.clock.advance(DAY - MINUTE);
        assert_eq!(expired_rows(&store).await, 0);
        store.clock.advance(MINUTE);
        assert_eq!(expired_rows(&store).await, 1);
        assert_eq!(store.rows_in("mail_upload").await, 0);
    }

    async fn the_uploads_of_a_mailbox_are_measured_until_they_expire(store) {
        let mailbox = TestMailbox::create(&store).await;
        let bytes = async |mailbox_id| store.mail.upload_bytes(mailbox_id, store.now()).await.expect("measured");
        assert_eq!(bytes(mailbox.id).await, 0);
        let file = upload(mailbox.id, store.now());
        let size = file.content.len() as i64;
        store.mail.add_upload(file).await.expect("the upload is saved");
        store.clock.advance(MINUTE);
        store.mail.add_upload(upload(mailbox.id, store.now())).await.expect("the upload is saved");
        assert_eq!(bytes(mailbox.id).await, 2 * size);
        assert_eq!(bytes(ids::new_id()).await, 0);
        store.clock.advance(DAY - MINUTE);
        assert_eq!(bytes(mailbox.id).await, size);
    }

    async fn an_approval_is_decided_once(store) {
        let mailbox = TestMailbox::create(&store).await;
        let first = approval(mailbox.id, START);
        let second = approval(mailbox.id, START + MINUTE);
        for asked in [&second, &first] {
            store.mail.add_approval(asked.clone()).await.expect("the request is saved");
        }

        let waiting = async || store.mail.waiting_approvals(mailbox.id).await.expect("the requests are readable");
        assert_eq!(waiting().await, [first.clone(), second.clone()]);
        let decisions = [MailApprovalState::Approved, MailApprovalState::Rejected];
        let decided = together(decisions.map(|state| decide(&store, &first, state))).await;
        let decided = only(decided.into_iter().flatten().collect());
        assert!(decisions.contains(&decided.state));
        let expected = MailApproval {
            state: decided.state,
            decided_by_user_id: Some(Uuid::from_u128(5)),
            decided_at: Some(store.now()),
            ..first.clone()
        };
        assert_eq!(decided, expected);
        assert_eq!(waiting().await, slice::from_ref(&second));
        let foreign = MailApproval { mailbox_id: ids::new_id(), ..second };
        assert_eq!(decide(&store, &foreign, MailApprovalState::Approved).await, None);
    }

    async fn an_approval_follows_its_draft_and_ends_with_it(store) {
        let mailbox = TestMailbox::create(&store).await;
        let draft = |subject: &str| NewMailMessage {
            destination: MailDestination::Role(MailFolderRole::Drafts),
            flags: MailFlags::DRAFT,
            ..mailbox.message(subject)
        };
        let first = mailbox.add(draft("First")).await;
        let asked = MailApproval { draft_id: first.id, ..approval(mailbox.id, START) };
        let unrelated = approval(mailbox.id, START + MINUTE);
        for asked in [&asked, &unrelated] {
            store.mail.add_approval(asked.clone()).await.expect("the request is saved");
        }

        let second = draft("Second");
        let second_id = second.id;
        store.mail.replace_draft(Some(first.id), second, store.now()).await.expect("the draft is saved again");
        let waiting = async || store.mail.waiting_approvals(mailbox.id).await.expect("the requests are readable");
        let moved = MailApproval { draft_id: second_id, ..asked.clone() };
        assert_eq!(waiting().await, [moved.clone(), unrelated.clone()]);
        assert_eq!(store.mail.approval(mailbox.id, asked.id).await.expect("readable"), Some(moved));
        mailbox.delete(&[second_id]).await;
        assert_eq!(waiting().await, [unrelated]);
        assert_eq!(store.mail.approval(mailbox.id, asked.id).await.expect("readable"), None);
    }

    async fn an_approval_waits_again_only_while_its_draft_is_there(store) {
        let mailbox = TestMailbox::create(&store).await;
        let message = mailbox.add_one("Draft").await;
        let asked = MailApproval { draft_id: message.id, ..approval(mailbox.id, START) };
        store.mail.add_approval(asked.clone()).await.expect("the request is saved");
        let reopen = async || store.mail.reopen_approval(mailbox.id, asked.id).await.expect("answered");
        assert!(!reopen().await);
        assert!(decide(&store, &asked, MailApprovalState::Approved).await.is_some());
        assert!(reopen().await);
        assert_eq!(store.mail.waiting_approvals(mailbox.id).await.expect("readable"), slice::from_ref(&asked));
        assert!(decide(&store, &asked, MailApprovalState::Rejected).await.is_some());
        assert!(!reopen().await);

        let sent = MailApproval { id: ids::new_id(), ..asked };
        store.mail.add_approval(sent.clone()).await.expect("the request is saved");
        assert!(decide(&store, &sent, MailApprovalState::Approved).await.is_some());
        mailbox.delete(&[message.id]).await;
        assert!(!store.mail.reopen_approval(mailbox.id, sent.id).await.expect("answered"));
    }

    async fn a_decided_approval_is_forgotten_with_the_activity(store) {
        let mailbox = TestMailbox::create(&store).await;
        let (decided, waiting) = (approval(mailbox.id, START), approval(mailbox.id, START));
        for asked in [&decided, &waiting] {
            store.mail.add_approval(asked.clone()).await.expect("the request is saved");
        }

        assert!(decide(&store, &decided, MailApprovalState::Rejected).await.is_some());
        store.clock.set_wall_clock(START + 90 * DAY);
        assert_eq!(expired_rows(&store).await, 0);
        store.clock.advance(HOUR);
        assert_eq!(expired_rows(&store).await, 1);
        assert_eq!(store.mail.approval(mailbox.id, decided.id).await.expect("readable"), None);
        assert_eq!(store.mail.approval(mailbox.id, waiting.id).await.expect("readable"), Some(waiting));
    }

    async fn the_activity_of_an_agent_is_listed_counted_and_forgotten(store) {
        let (agent, other) = (ids::new_id(), ids::new_id());
        let sent = activity(agent, "send", START);
        let refused = AgentActivity { refused: true, ..activity(agent, "send", START + HOUR) };
        let read = AgentActivity { mailbox_id: None, detail: None, ..activity(agent, "read", START + 2 * HOUR) };
        for entry in [&sent, &refused, &read, &activity(other, "send", START)] {
            store.mail.add_agent_activity(entry.clone()).await.expect("the activity is saved");
        }

        let list = async |limit| store.mail.agent_activity(agent, limit).await.expect("the activity is readable");
        assert_eq!(list(10).await, [read.clone(), refused, sent]);
        assert_eq!(list(1).await, [read]);
        for (action, since, expected) in
            [("send", START, 1), ("send", START + MINUTE, 0), ("read", START, 1), ("delete", START, 0)]
        {
            let counted = store.mail.count_agent_activity(agent, action, since).await.expect("readable");
            assert_eq!(counted, expected, "{action} since {since}");
        }

        store.clock.set_wall_clock(START + 90 * DAY);
        assert_eq!(expired_rows(&store).await, 0);
        store.clock.advance(HOUR);
        assert_eq!(expired_rows(&store).await, 2);
        assert_eq!(list(10).await.len(), 2);
    }

    async fn the_delivery_state_of_a_sent_message_changes_from_its_last_value(store) {
        let mailbox = TestMailbox::create(&store).await;
        let outbound_id = ids::new_id();
        let sent = NewMailMessage {
            destination: MailDestination::Role(MailFolderRole::Sent),
            outbound_message_id: Some(outbound_id),
            ..mailbox.message("Hello")
        };
        let sent = mailbox.add(sent).await;
        let append = |letter: &'static str| -> DeliveryChange {
            Arc::new(move |before| format!("{}{letter}", before.unwrap_or("start-")))
        };
        let letters = ["a", "b", "c", "d"];
        let changes = letters.into_iter().map(|letter| {
            store.mail.set_delivery(mailbox.id, outbound_id, append(letter))
        });
        for changed in together(changes).await {
            assert!(changed.expect("the state is saved").is_some());
        }

        let stored = mailbox.existing(sent.id).await.expect("the message exists");
        let state = stored.delivery_json.expect("the state is kept");
        assert_eq!(state.len(), "start-abcd".len());
        assert!(state.starts_with("start-") && letters.iter().all(|letter| state[6..].contains(letter)), "{state}");
        assert_eq!(stored.change_sequence, sent.change_sequence + 4);
        for (mailbox_id, message_id) in [(mailbox.id, ids::new_id()), (ids::new_id(), outbound_id)] {
            let unknown = store.mail.set_delivery(mailbox_id, message_id, append("x")).await;
            assert_eq!(unknown.expect("the change is answered"), None);
        }
    }

    async fn a_mailbox_sends_up_to_its_daily_limit(store) {
        let mailbox = TestMailbox::create(&store).await;
        let count = async |mailbox_id, recipients, limit| {
            store.mail.try_count_send(mailbox_id, recipients, limit, store.now()).await.expect("answered")
        };
        for (recipients, limit, expected) in
            [(6, Some(10), true), (5, Some(10), false), (4, Some(10), true), (1, Some(10), false), (50, None, true)]
        {
            assert_eq!(count(mailbox.id, recipients, limit).await, expected, "{recipients} of {limit:?}");
        }

        assert!(!count(ids::new_id(), 1, None).await);
        store.clock.advance(12 * HOUR);
        let allowed = together((0..8).map(|_| count(mailbox.id, 2, Some(10)))).await;
        assert_eq!(allowed.into_iter().filter(|allowed| *allowed).count(), 5);
    }

    async fn discarded_mail_goes_after_its_days_and_removals_are_forgotten_later(store) {
        let mailbox = TestMailbox::create(&store).await;
        let start = mailbox.usage().await.change_sequence;
        let kept = mailbox.add_one("Kept").await;
        let spam = NewMailMessage {
            destination: MailDestination::Role(MailFolderRole::Spam),
            ..mailbox.message("Spam")
        };
        let spam = mailbox.add(spam).await;
        let trashed = mailbox.add_one("Trashed later").await;
        store.clock.advance(10 * DAY);
        mailbox.move_to(&[trashed.id], MailFolderRole::Trash).await;
        store.clock.set_wall_clock(START + 30 * DAY);
        assert_eq!(expired_rows(&store).await, 0);
        store.clock.advance(MINUTE);
        assert_eq!(expired_rows(&store).await, 1);
        assert_eq!(mailbox.existing(spam.id).await, None);
        assert!(mailbox.existing(trashed.id).await.is_some());

        store.clock.set_wall_clock(START + 40 * DAY + MINUTE);
        assert_eq!(expired_rows(&store).await, 1);
        assert_eq!(mailbox.existing(trashed.id).await, None);
        assert_eq!(mailbox.existing(kept.id).await, Some(kept));
        let changes = store.mail.changes(mailbox.id, start, 100).await.expect("the changes are readable");
        assert_eq!((changes.needs_resync, changes.removals.len()), (false, 3));

        store.clock.set_wall_clock(START + 101 * DAY);
        assert_eq!(expired_rows(&store).await, 3);
        let changes = store.mail.changes(mailbox.id, start, 100).await.expect("the changes are readable");
        assert!(changes.needs_resync);
        let current = store.mail.changes(mailbox.id, changes.next_since, 100).await.expect("readable");
        assert!(!current.needs_resync);
        assert_eq!(mailbox.usage().await.message_count, 1);
    }

    async fn discarded_mail_without_a_limit_is_kept(store) {
        let store = store.reopen_with(|options| options.mail.discarded_days = 0).await;
        let mailbox = TestMailbox::create(&store).await;
        let message = mailbox.add_one("Hello").await;
        mailbox.move_to(&[message.id], MailFolderRole::Trash).await;
        store.clock.advance(400 * DAY);
        store.maintain().await;
        assert!(mailbox.existing(message.id).await.is_some());
    }

    async fn a_deleted_mailbox_is_purged_step_by_step_and_leaves_nothing(store) {
        let mailbox = TestMailbox::create(&store).await;
        let neighbour = TestMailbox::create(&store).await;
        let kept = neighbour.add_one("Kept").await;
        let mut messages: Vec<NewMailMessage> =
            (0..450).map(|number| new_message(mailbox.id, &format!("Message {number}"), store.now())).collect();
        messages[0].written_to = vec![MailContact { address: "bob@example.org".to_owned(), name: None }];
        store.mail.add(messages).await.expect("the messages are stored");
        store.mail.add_upload(upload(mailbox.id, store.now())).await.expect("the upload is saved");
        store.mail.add_approval(approval(mailbox.id, store.now())).await.expect("the request is saved");
        fill_personal_mail(&store, &mailbox).await;
        let mut steps = 0;
        while !store.mail.purge_mailbox_step(mailbox.id, store.now()).await.expect("the step is done") {
            steps += 1;
            assert!(steps < 20, "the purge never ends");
        }

        assert!(steps >= 3, "{steps} steps");
        assert!(store.mail.purge_mailbox_step(mailbox.id, store.now()).await.expect("nothing is left"));
        neighbour.delete(&[kept.id]).await;
        while !store.mail.purge_mailbox_step(neighbour.id, store.now()).await.expect("the step is done") {}
        for table in MAIL_TABLES {
            assert_eq!(store.rows_in(table).await, 0, "{table}");
        }

        store.mail.ensure_mailbox(TENANT_A, mailbox.id, store.now()).await.expect("the mailbox starts again");
        assert_eq!(mailbox.folders().await.len(), 6);
    }
}
