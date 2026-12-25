use std::sync::Arc;

use eggmail_sdk_core::changes::Change;
use eggmail_sdk_core::exchange::{Announced, Answer, Event, Request};
use eggmail_sdk_core::model::{ConversationPage, ListFilter};
use eggmail_sdk_core::outgoing::{Composition, OutgoingAttachment, OutgoingState};
use eggmail_sdk_core::{CoreError, MailCore};
use serde_json::{Value, json};

const BOX: &str = "box";
const INBOX: &str = "inbox";
const TRASH: &str = "trash";
const NOW: i64 = 1_800_000_000_000;
const LATER: i64 = NOW + 60 * 60 * 1_000;

fn ok(body: &Value) -> Answer {
    Answer { status: 200, body: body.to_string(), retry_after_seconds: None }
}

fn failed(status: u16) -> Answer {
    Answer {
        status,
        body: json!({ "reason": "because", "detail": "It did not work." }).to_string(),
        retry_after_seconds: None,
    }
}

fn mailbox(change_sequence: i64) -> Value {
    json!({ "items": [{ "id": BOX, "address": "lan@example.com", "displayName": "Lan", "permission": "manage",
        "status": "active", "changeSequence": change_sequence }] })
}

fn folders() -> Value {
    json!([
        { "id": INBOX, "role": "inbox", "name": "Inbox", "messageCount": 3, "unseenCount": 2 },
        { "id": TRASH, "role": "trash", "name": "Trash", "messageCount": 0, "unseenCount": 0 },
        { "id": "asleep", "role": "snoozed", "name": "Snoozed", "messageCount": 0, "unseenCount": 0 },
    ])
}

fn message(id: &str, thread: &str, minute: u32, members: &Value) -> Value {
    let mut message = json!({
        "id": id, "threadId": thread, "folderId": INBOX, "kind": "received", "subject": format!("Subject {id}"),
        "receivedAt": format!("2027-01-15T08:{minute:02}:00.000Z"), "from": { "name": "Đặng Lan", "address": "lan@shop.example" },
        "isSeen": false, "isFlagged": false, "keywords": [], "changeSequence": 1, "a member of the future": true,
    });
    let members = members.as_object().expect("members").clone();
    message.as_object_mut().expect("an object").extend(members);
    message
}

struct Phone {
    core: Arc<MailCore>,
}

impl Phone {
    fn new() -> Self {
        Self { core: MailCore::open(String::new()).expect("a store in memory") }
    }

    fn with_mail() -> Self {
        let phone = Self::new();
        phone.core.refresh();
        phone.answers("/mailboxes", &ok(&mailbox(10)));
        phone.answers("/folders", &ok(&json!({ "items": folders() })));
        phone.core.open_folder(BOX.to_owned(), INBOX.to_owned()).expect("the folder opens");
        let mail = [
            message("c", "two", 30, &json!({})),
            message("b", "one", 20, &json!({})),
            message("a", "one", 10, &json!({ "isSeen": true })),
        ];
        phone.answers("/messages?folderId=inbox", &ok(&json!({ "items": mail, "next_cursor": "older" })));
        phone
    }

    fn requests(&self, now: i64) -> Vec<Request> {
        self.core.take_requests(now).expect("the requests are readable")
    }

    fn only_request(&self, now: i64) -> Request {
        let mut requests = self.requests(now);
        assert_eq!(requests.len(), 1, "{requests:?}");
        requests.remove(0)
    }

    fn answer(&self, request: &Request, answer: &Answer) -> Vec<Event> {
        self.core.finish_request(request.id, answer.clone(), NOW).expect("the answer is taken in")
    }

    fn answers(&self, path: &str, answer: &Answer) -> Vec<Event> {
        let request = self.only_request(NOW);
        assert!(request.path.contains(path), "{} is asked instead of {path}", request.path);
        self.answer(&request, answer)
    }

    fn inbox(&self) -> ConversationPage {
        self.list(ListFilter::All)
    }

    fn list(&self, filter: ListFilter) -> ConversationPage {
        self.core.conversations(BOX.to_owned(), INBOX.to_owned(), filter, 50).expect("the list is readable")
    }

    fn ids(&self) -> Vec<String> {
        self.inbox().conversations.into_iter().map(|conversation| conversation.id).collect()
    }

    fn unread(&self) -> i64 {
        self.core.folders(BOX.to_owned()).expect("the folders are readable")[0].unseen_count
    }

    fn changes(&self, change: Change) -> i64 {
        self.core.change(BOX.to_owned(), change, NOW).expect("the change is kept")
    }

    fn announce(&self, change_sequence: i64) {
        let announced = vec![Announced { mailbox_id: BOX.to_owned(), change_sequence }];
        self.core.follow_changes(announced).expect("the announcement is read");
    }
}

fn of(ids: &[&str]) -> Change {
    Change { message_ids: ids.iter().map(|id| (*id).to_owned()).collect(), ..Change::default() }
}

fn letter() -> Composition {
    Composition { to: vec!["minh@example.org".to_owned()], subject: "Hello".to_owned(), ..Composition::default() }
}

#[test]
fn conversations_are_grouped_newest_first_and_older_ones_are_asked_for() {
    let phone = Phone::with_mail();
    let page = phone.inbox();
    assert_eq!(phone.ids(), ["two", "one"]);
    let one = &page.conversations[1];
    assert_eq!((one.message_count, one.unseen_count, one.latest.id.as_str()), (2, 1, "b"));
    assert!(page.has_more && page.is_loaded);

    phone.core.load_older(BOX.to_owned(), INBOX.to_owned()).expect("older mail is wanted");
    let old = json!({ "items": [message("z", "zero", 1, &json!({}))], "next_cursor": null });
    phone.answers("cursor=older", &ok(&old));
    assert_eq!(phone.ids(), ["two", "one", "zero"]);
    assert!(!phone.inbox().has_more);
}

#[test]
fn a_change_shows_at_once_and_stays_after_the_answer() {
    let phone = Phone::with_mail();
    phone.changes(Change { is_seen: Some(true), ..of(&["b", "c"]) });
    assert_eq!((phone.unread(), phone.list(ListFilter::Unread).conversations.len()), (0, 0));

    let request = phone.only_request(NOW);
    assert_eq!(request.body.as_deref(), Some(r#"{"isSeen":true,"messageIds":["b","c"]}"#));
    let changed: Vec<Value> = ["b", "c"]
        .iter()
        .map(|id| {
            json!({ "id": id, "threadId": "x", "folderId": INBOX,
        "previousFolderId": INBOX, "isSeen": true, "isFlagged": false, "keywords": [], "changeSequence": 11 })
        })
        .collect();
    phone.answer(&request, &ok(&json!({ "changed": changed })));
    assert_eq!(phone.list(ListFilter::Unread).conversations.len(), 0);
}

#[test]
fn a_refused_change_is_taken_back_and_said() {
    let phone = Phone::with_mail();
    phone.changes(Change { move_to: Some(TRASH.to_owned()), ..of(&["c"]) });
    assert_eq!(phone.ids(), ["one"]);
    let events = phone.answers("/messages/update", &failed(409));
    assert_eq!(phone.ids(), ["two", "one"]);
    let is_said = events.iter().any(|event| {
        matches!(event, Event::ChangeRefused { problem, .. }
        if problem.reason.as_deref() == Some("because") && problem.status == 409)
    });
    assert!(is_said, "{events:?}");
}

#[test]
fn a_change_waits_without_a_connection_and_keeps_its_order() {
    let phone = Phone::with_mail();
    phone.changes(Change { is_flagged: Some(true), ..of(&["c"]) });
    phone.changes(Change { is_flagged: Some(false), ..of(&["c"]) });
    let events = phone.answers("/messages/update", &failed(0));
    assert!(events.contains(&Event::ConnectionChanged { is_online: false }));
    assert!(phone.requests(NOW + 1).is_empty());
    assert!(phone.core.next_look(NOW).expect("a time").is_some());

    let again = phone.only_request(LATER);
    assert!(again.body.expect("a body").contains("true"), "the first change goes first");
}

#[test]
fn a_change_can_be_undone_until_it_leaves() {
    let phone = Phone::with_mail();
    let change = phone.core.change(BOX.to_owned(), Change { is_deletion: true, ..of(&["c"]) }, LATER).expect("kept");
    assert_eq!(phone.ids(), ["one"]);
    assert!(phone.requests(NOW).is_empty());
    assert!(phone.core.undo_change(BOX.to_owned(), change).expect("undone"));
    assert_eq!(phone.ids(), ["two", "one"]);

    let change = phone.changes(Change { is_deletion: true, ..of(&["c"]) });
    phone.only_request(NOW);
    assert!(!phone.core.undo_change(BOX.to_owned(), change).expect("too late"));
}

#[test]
fn news_of_the_server_does_not_undo_a_waiting_change() {
    let phone = Phone::with_mail();
    phone.core.change(BOX.to_owned(), Change { is_seen: Some(true), ..of(&["c"]) }, LATER).expect("kept");
    phone.announce(12);
    let news = message("c", "two", 30, &json!({ "isFlagged": true, "changeSequence": 12 }));
    let page = json!({ "nextSince": 12, "folders": folders(), "messages": [news], "removals": [] });
    phone.answers("/changes?since=10", &ok(&page));
    let latest = phone.inbox().conversations[0].latest.clone();
    assert!(latest.is_seen && latest.is_flagged);
}

#[test]
fn new_moved_and_deleted_mail_is_followed() {
    let phone = Phone::with_mail();
    phone.announce(15);
    let page = json!({
        "nextSince": 15, "folders": folders(),
        "messages": [
            message("d", "three", 40, &json!({ "changeSequence": 13 })),
            message("c", "two", 30, &json!({ "folderId": TRASH, "changeSequence": 14 })),
        ],
        "removals": [
            { "messageId": "c", "folderId": INBOX, "wasMoved": true, "changeSequence": 14 },
            { "messageId": "a", "folderId": INBOX, "wasMoved": false, "changeSequence": 15 },
        ],
    });
    phone.answers("/changes", &ok(&page));
    assert_eq!(phone.ids(), ["three", "one"]);
    assert_eq!(phone.inbox().conversations[1].message_count, 1);
    phone.announce(15);
    assert!(phone.requests(NOW).is_empty(), "nothing is new");
}

#[test]
fn mail_older_than_what_was_loaded_does_not_appear_alone() {
    let phone = Phone::with_mail();
    phone.announce(11);
    let old = message("old", "ancient", 2, &json!({ "changeSequence": 11 }));
    let page = json!({ "nextSince": 11, "folders": folders(), "messages": [old], "removals": [] });
    phone.answers("/changes", &ok(&page));
    assert_eq!(phone.ids(), ["two", "one"]);
}

#[test]
fn the_lists_are_read_again_when_the_server_forgot_what_was_removed() {
    let phone = Phone::with_mail();
    phone.announce(99);
    let page = json!({ "nextSince": 99, "needsResync": true, "folders": folders(), "messages": [], "removals": [] });
    phone.answers("/changes", &ok(&page));
    assert!(!phone.inbox().is_loaded);
    phone.answers("/messages?folderId=inbox", &ok(&json!({ "items": [message("n", "new", 50, &json!({}))] })));
    assert_eq!(phone.ids(), ["new"]);
}

#[test]
fn a_letter_is_sent_once_with_its_file() {
    let phone = Phone::with_mail();
    let id = phone.core.new_outgoing_id();
    let file = OutgoingAttachment {
        file_name: "báo giá.pdf".to_owned(),
        content_type: "application/pdf".to_owned(),
        file: Some("/tmp/offer.pdf".to_owned()),
        ..OutgoingAttachment::default()
    };
    let letter = Composition { attachments: vec![file], ..letter() };
    phone.core.send(id.clone(), BOX.to_owned(), letter, NOW).expect("the letter waits");

    let upload = phone.only_request(NOW);
    assert_eq!(upload.path, "/api/v1/mail/mailboxes/box/uploads?fileName=b%C3%A1o%20gi%C3%A1.pdf");
    assert_eq!(upload.file.as_deref(), Some("/tmp/offer.pdf"));
    phone.answer(&upload, &ok(&json!({ "id": "upload-1" })));

    let first = phone.only_request(NOW);
    assert!(first.body.as_deref().expect("a body").contains(r#""attachments":[{"uploadId":"upload-1"}]"#));
    phone.answer(&first, &failed(503));
    assert!(phone.requests(NOW).is_empty());
    let second = phone.only_request(LATER);
    let key = |request: &Request| request.headers.iter().find(|header| header.name == "Idempotency-Key").cloned();
    assert_eq!(key(&first), key(&second));
    assert!(key(&first).is_some_and(|key| key.value == id));
    phone.answer(&second, &ok(&json!({ "id": "sent", "threadId": "t", "status": "queued" })));
    assert!(phone.core.outgoing(BOX.to_owned()).expect("readable").is_empty());
}

#[test]
fn a_letter_can_be_taken_back_while_it_waits() {
    let phone = Phone::with_mail();
    let id = phone.core.new_outgoing_id();
    phone.core.send(id.clone(), BOX.to_owned(), letter(), LATER).expect("the letter waits");
    let back = phone.core.take_back(id.clone(), LATER).expect("readable").expect("still here");
    assert_eq!((back.state, back.composition.subject.as_str()), (OutgoingState::Editing, "Hello"));

    phone.core.send(id.clone(), BOX.to_owned(), letter(), NOW).expect("the letter waits");
    phone.only_request(NOW);
    assert!(phone.core.take_back(id, NOW).expect("readable").is_none(), "it is on its way");
}

#[test]
fn a_refused_letter_stays_with_the_reason() {
    let phone = Phone::with_mail();
    phone.core.send(phone.core.new_outgoing_id(), BOX.to_owned(), letter(), NOW).expect("the letter waits");
    phone.answers("/send", &failed(403));
    let kept = phone.core.outgoing(BOX.to_owned()).expect("readable").remove(0);
    assert_eq!(kept.state, OutgoingState::Refused);
    assert_eq!(kept.problem.and_then(|problem| problem.reason).as_deref(), Some("because"));
    assert!(phone.requests(LATER).is_empty());
}

#[test]
fn a_draft_typed_on_while_it_is_saved_is_saved_again() {
    let phone = Phone::with_mail();
    let id = phone.core.new_outgoing_id();
    phone.core.save_draft(id.clone(), BOX.to_owned(), letter(), NOW).expect("kept");
    let first = phone.only_request(NOW);
    assert_eq!((first.method.as_str(), first.path.ends_with("/drafts")), ("POST", true));
    let longer = Composition { subject: "Hello again".to_owned(), ..letter() };
    phone.core.save_draft(id, BOX.to_owned(), longer, NOW).expect("kept");
    phone.answer(&first, &ok(&json!({ "id": "draft-1" })));

    let requests = phone.requests(NOW);
    let second = requests.iter().find(|request| request.method == "PUT").expect("the new text is saved");
    assert!(second.path.ends_with("/drafts/draft-1") && second.body.as_deref().unwrap_or_default().contains("again"));
}

#[test]
fn a_refused_token_stops_everything_until_there_is_a_new_one() {
    let phone = Phone::with_mail();
    phone.announce(11);
    assert_eq!(phone.answers("/changes", &failed(401)), [Event::TokenRefused]);
    assert!(phone.requests(LATER).is_empty());
    phone.core.token_renewed();
    assert!(phone.only_request(NOW).path.contains("/changes?since=10"));
}

#[test]
fn a_message_is_read_once_and_found_without_accents() {
    let phone = Phone::with_mail();
    let open = || phone.core.open_message(BOX.to_owned(), "c".to_owned(), NOW).expect("readable");
    assert!(open().is_none());
    let whole =
        message("c", "two", 30, &json!({ "text": "Chào", "html": null, "to": [{ "address": "lan@example.com" }] }));
    phone.answers("/messages/c", &ok(&whole));
    assert_eq!(open().expect("kept").text.as_deref(), Some("Chào"));
    assert!(phone.requests(NOW).is_empty());

    let results = phone.core.search(BOX.to_owned(), "dang subject".to_owned()).expect("readable");
    assert_eq!((results.messages.len(), results.is_from_server), (3, false));
    phone.answers("/messages?q=dang%20subject", &ok(&json!({ "items": [] })));
    let results = phone.core.search_results(BOX.to_owned(), "dang subject".to_owned()).expect("readable");
    assert_eq!((results.messages.len(), results.is_from_server), (0, true));
}

#[test]
fn a_mailbox_that_was_taken_away_leaves_nothing() {
    let phone = Phone::with_mail();
    phone.core.refresh();
    phone.answers("/mailboxes", &ok(&json!({ "items": [] })));
    assert!(phone.core.mailboxes().expect("readable").is_empty());
    assert!(phone.inbox().conversations.is_empty());
}

#[test]
fn everything_stays_on_the_phone_and_goes_at_sign_out() {
    let folder = std::env::temp_dir().join(format!("eggmail-sdk-{}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("a folder");
    let path = folder.join("mail.db").to_string_lossy().into_owned();
    let open = || MailCore::open(path.clone());
    let core = open().expect("a new store");
    core.refresh();
    let request = core.take_requests(NOW).expect("readable").remove(0);
    core.finish_request(request.id, ok(&mailbox(1)), NOW).expect("taken in");
    drop(core);
    let core = open().expect("the same store");
    assert_eq!(core.mailboxes().expect("readable").len(), 1);
    core.forget_everything().expect("forgotten");
    assert!(core.mailboxes().expect("readable").is_empty());
    drop(core);

    let newer = rusqlite::Connection::open(&path).expect("the file");
    newer.pragma_update(None, "user_version", 99).expect("a newer version");
    drop(newer);
    assert!(matches!(open(), Err(CoreError::MadeByNewerVersion)));
}
