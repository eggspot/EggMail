use bytes::Bytes;
use eggmail_core::{ids, timestamps};
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{MailFolderRole, MailMessage, Mailbox, MailboxPermission};
use http::Method;
use serde_json::{Value, json};

use crate::api_mail::{ANNA, LAN, MailRig, OWN_MAILBOXES, has_reason};
use crate::api_rig::{Answer, Client, items_of, one_with, text_of, texts_of};
use crate::stores::{SECOND, TestStore, only};

const EVENTS: &str = "/api/v1/mail/calendar-events";
const CALENDARS: &str = "/api/v1/mail/calendars";
const CONTACTS: &str = "/api/v1/mail/contacts";
const SHARING: &str = "/api/v1/mail/sharing";
const ADDRESS_BOOKS: &str = "/api/v1/mail/address-books";
const NOVEMBER: &str = "?from=2026-11-01T00:00:00Z&to=2026-12-01T00:00:00Z";
const BEN: &str = "ben@example.com";

struct Colleagues {
    rig: MailRig,
    ben: Client,
    ben_mailbox: Mailbox,
}

impl Colleagues {
    async fn new(store: TestStore) -> Self {
        let rig = MailRig::new(store).await;
        let ben_mailbox = rig.open_mailbox(&rig.acme, BEN, &[]).await;
        rig.mail.ensure_mailbox(ben_mailbox.tenant_id, ben_mailbox.id, rig.now()).await.expect("the folders are made");
        let user = rig.add_user("ben", eggmail_storage::records::DashboardRole::Member, Some(&rig.acme)).await;
        rig.permit(&user, &ben_mailbox, MailboxPermission::Manage).await;
        let ben = rig.signed_in("ben").await;
        Self { rig, ben, ben_mailbox }
    }

    async fn carry_the_mail(&self) {
        for delivery in self.rig.claim_deliveries().await {
            let to = delivery.recipient.as_str().to_owned();
            let raw = self.rig.queued_message(delivery.message_id).await;
            for mailbox in [&self.rig.mailbox, &self.ben_mailbox] {
                if mailbox.address == to {
                    self.rig.arrives(mailbox, delivery.envelope_from.as_str(), true, &raw).await;
                }
            }
        }
        self.rig.deliver_everything(self.rig.now()).await;
        self.rig.pass(SECOND);
    }

    async fn newest_of_ben(&self) -> MailMessage {
        let inbox = self.rig.mail_in(&self.ben_mailbox, MailFolderRole::Inbox).await;
        inbox.into_iter().max_by_key(|message| message.id).expect("mail for Ben")
    }

    async fn accepted_by_ben(&self, event: Value) -> Answer {
        let made = self.rig.anna.post(EVENTS, event).await.is_created();
        self.carry_the_mail().await;
        self.ben_answers("accepted").await;
        made
    }

    async fn ben_answers(&self, answer: &str) {
        let invitation = self.invitation_path(&self.newest_of_ben().await);
        assert!(self.ben.post(&invitation, json!({ "answer": answer })).await.status.is_success());
        let shown = self.ben.get(&invitation).await.is_ok();
        assert_eq!((&shown["myAnswer"], &shown["canAnswer"]), (&json!(answer), &json!(true)), "{shown:?}");
        self.carry_the_mail().await;
    }

    async fn subjects_of_ben(&self) -> Vec<String> {
        let inbox = self.rig.mail_in(&self.ben_mailbox, MailFolderRole::Inbox).await;
        let mut subjects: Vec<String> = inbox.into_iter().filter_map(|message| message.subject).collect();
        subjects.sort();
        subjects
    }

    fn invitation_path(&self, message: &MailMessage) -> String {
        let mailbox = ids::compact(self.ben_mailbox.id);
        format!("{OWN_MAILBOXES}/{mailbox}/messages/{}/invitation", ids::compact(message.id))
    }
}

fn meeting(members: Value) -> Value {
    let mut event = json!({
        "summary": "Planning", "start": "2026-11-02T09:00", "end": "2026-11-02T10:00", "timeZone": "Europe/Berlin",
    });
    event.as_object_mut().expect("an object").extend(members.as_object().expect("members").clone());
    event
}

fn days(events: &Answer) -> Vec<&str> {
    texts_of(events.items(), "startsAt").into_iter().map(|at| &at[..10]).collect()
}

fn first_id(answer: &Answer) -> String {
    text_of(&answer.items()[0]["id"]).to_owned()
}

on_both_stores! {
    async fn an_event_is_kept_in_the_first_calendar(store) {
        let rig = MailRig::new(store).await;
        let calendars = rig.anna.get(CALENDARS).await.is_ok();
        let [first] = calendars.items() else {
            panic!("one calendar is expected: {calendars:?}");
        };
        let made = rig.anna.post(EVENTS, meeting(json!({ "location": "Room 1", "reminders": [15] }))).await.is_created();
        assert_eq!((&made["calendarId"], &made["timeZone"]), (&first["id"], &json!("Europe/Berlin")));
        assert_eq!(made.string("startsAt"), "2026-11-02T08:00:00.000Z");
        let seen = rig.anna.get(&format!("{EVENTS}{NOVEMBER}")).await.is_ok();
        assert_eq!(texts_of(seen.items(), "summary"), ["Planning"]);
        let path = format!("{EVENTS}/{}", made.id());
        rig.anna.put(&path, meeting(json!({ "summary": "Moved", "start": "2026-11-03T09:00", "end": "2026-11-03T10:00" })))
            .await.is_ok();
        let moved = rig.anna.get(&path).await.is_ok();
        assert_eq!((moved.string("summary"), &moved["location"]), ("Moved", &Value::Null));

        let reader = rig.member("reader", MailboxPermission::Manage).await;
        reader.get(&path).await.is_problem(ErrorCode::NotFound);
        reader.delete(&path).await.is_problem(ErrorCode::NotFound);
        assert!(reader.get(&format!("{EVENTS}{NOVEMBER}")).await.is_ok().items().is_empty());
        rig.anna.delete(&path).await.has_no_content();
        rig.anna.get(&path).await.is_problem(ErrorCode::NotFound);
    }

    async fn events_are_found_by_their_words_whenever_they_take_place(store) {
        let people = Colleagues::new(store).await;
        let (anna, ben) = (&people.rig.anna, &people.ben);
        for event in [
            json!({ "summary": "Kiln visit", "start": "2020-01-02T09:00", "end": "2020-01-02T10:00" }),
            json!({ "summary": "Talk", "location": "Kiln hall", "start": "2031-01-02T09:00", "end": "2031-01-02T10:00" }),
            json!({ "summary": "Kiln secret", "isPrivate": true }),
            json!({ "summary": "Lunch" }),
        ] {
            anna.post(EVENTS, meeting(event)).await.is_created();
        }
        let search = |words: &str| format!("{EVENTS}?q={words}");
        let own = anna.get(&search("kiln")).await.is_ok();
        assert_eq!(texts_of(own.items(), "summary"), ["Kiln visit", "Kiln secret", "Talk"]);
        assert!(anna.get(&search("100%25")).await.is_ok().items().is_empty());
        anna.get(&search(&"k".repeat(201))).await.is_problem(ErrorCode::ValidationFailed);
        assert!(ben.get(&search("kiln")).await.is_ok().items().is_empty());

        let calendar = first_id(&anna.get(CALENDARS).await.is_ok());
        let shared = json!({ "people": [{ "address": BEN, "canWrite": false }] });
        anna.put(&format!("{SHARING}/{calendar}"), shared).await.is_ok();
        let seen = ben.get(&search("kiln")).await.is_ok();
        assert_eq!(texts_of(seen.items(), "summary"), ["Kiln visit", "Talk"]);

        let weekly = json!({
            "summary": "Standup", "start": "2020-01-02T09:00", "end": "2020-01-02T09:15", "recurrence": "FREQ=WEEKLY",
        });
        anna.post(EVENTS, meeting(weekly)).await.is_created();
        let standup = anna.get(&search("standup")).await.is_ok();
        let [next] = standup.items() else {
            panic!("a series is found once: {standup:?}");
        };
        let after = |days: i64| timestamps::iso_milliseconds(people.rig.now() + time::Duration::days(days));
        let ends_at = text_of(&next["endsAt"]);
        assert!(ends_at > after(0).as_str() && ends_at < after(8).as_str(), "{ends_at}");
    }

    async fn one_day_of_a_series_and_all_later_ones_are_changed_apart(store) {
        let rig = MailRig::new(store).await;
        let weekly = meeting(json!({ "recurrence": "FREQ=WEEKLY;COUNT=4" }));
        let made = rig.anna.post(EVENTS, weekly).await.is_created();
        let view = format!("{EVENTS}{NOVEMBER}");
        let all = rig.anna.get(&view).await.is_ok();
        assert_eq!(days(&all), ["2026-11-02", "2026-11-09", "2026-11-16", "2026-11-23"]);
        let second = all.items()[1]["occurrence"].as_str().expect("the day of a series").to_owned();
        let path = format!("{EVENTS}/{}", made.id());
        let later = meeting(json!({ "summary": "Later", "start": "2026-11-10T09:00", "end": "2026-11-10T10:00" }));
        rig.anna.put(&format!("{path}?occurrence={second}&scope=one"), later).await.is_ok();
        let changed = rig.anna.get(&view).await.is_ok();
        assert_eq!(days(&changed), ["2026-11-02", "2026-11-10", "2026-11-16", "2026-11-23"]);
        assert_eq!(texts_of(changed.items(), "summary"), ["Planning", "Later", "Planning", "Planning"]);

        let first = all.items()[0]["occurrence"].as_str().expect("the day of a series").to_owned();
        rig.anna.delete(&format!("{path}?occurrence={first}&scope=one")).await.has_no_content();
        assert_eq!(days(&rig.anna.get(&view).await.is_ok()), ["2026-11-10", "2026-11-16", "2026-11-23"]);
        let third = all.items()[2]["occurrence"].as_str().expect("the day of a series").to_owned();
        rig.anna.delete(&format!("{path}?occurrence={third}&scope=following")).await.has_no_content();
        assert_eq!(days(&rig.anna.get(&view).await.is_ok()), ["2026-11-10"]);
    }

    async fn a_series_is_split_without_losing_or_doubling_a_day(store) {
        let people = Colleagues::new(store).await;
        let (anna, ben) = (&people.rig.anna, &people.ben);
        let part = |members: Value| {
            let mut event = meeting(json!({ "recurrence": "FREQ=WEEKLY;COUNT=4", "attendees": [{ "address": BEN }] }));
            event.as_object_mut().expect("an object").extend(members.as_object().expect("members").clone());
            event
        };
        let made = people.accepted_by_ben(part(json!({}))).await;
        let view = format!("{EVENTS}{NOVEMBER}");
        let all = anna.get(&view).await.is_ok();
        let third = text_of(&all.items()[2]["occurrence"]).to_owned();
        let split = format!("{EVENTS}/{}?occurrence={third}&scope=following", made.id());

        let backwards = part(json!({ "start": "2026-11-16T11:00", "end": "2026-11-16T10:00" }));
        anna.put(&split, backwards).await.is_problem(ErrorCode::ValidationFailed);
        assert_eq!(anna.get(&view).await.is_ok().items().len(), 4, "a refused change takes no day away");

        let later = part(json!({ "summary": "Later", "start": "2026-11-16T11:00", "end": "2026-11-16T12:00" }));
        let new = anna.put(&split, later).await.is_ok();
        let changed = anna.get(&view).await.is_ok();
        assert_eq!(days(&changed), ["2026-11-02", "2026-11-09", "2026-11-16", "2026-11-23"]);
        assert_eq!(texts_of(changed.items(), "summary"), ["Planning", "Planning", "Later", "Later"]);
        assert!(anna.get(&format!("{EVENTS}?from=2026-12-01T00:00:00Z&to=2027-03-01T00:00:00Z")).await.is_ok()
            .items().is_empty(), "the four weeks stay four");
        people.carry_the_mail().await;
        assert_eq!(people.subjects_of_ben().await,
            ["Invitation: Later", "Invitation: Planning", "Updated invitation: Planning"]);
        assert_eq!(days(&ben.get(&view).await.is_ok()), ["2026-11-02", "2026-11-09"]);

        let first_of_new = text_of(&changed.items()[2]["occurrence"]).to_owned();
        let rest = format!("{EVENTS}/{}?occurrence={first_of_new}&scope=following", new.id());
        anna.delete(&rest).await.has_no_content();
        assert_eq!(days(&anna.get(&view).await.is_ok()), ["2026-11-02", "2026-11-09"]);
        anna.get(&format!("{EVENTS}/{}", new.id())).await.is_problem(ErrorCode::NotFound);
    }

    async fn a_guest_leaves_one_day_of_a_series_and_keeps_the_others(store) {
        let people = Colleagues::new(store).await;
        let (anna, ben) = (&people.rig.anna, &people.ben);
        let weekly = meeting(json!({ "recurrence": "FREQ=WEEKLY;COUNT=3", "attendees": [{ "address": BEN }] }));
        let made = people.accepted_by_ben(weekly).await;
        let view = format!("{EVENTS}{NOVEMBER}");
        let second = text_of(&anna.get(&view).await.is_ok().items()[1]["occurrence"]).to_owned();
        let without_ben = meeting(json!({ "start": "2026-11-09T09:00", "end": "2026-11-09T10:00" }));
        anna.put(&format!("{EVENTS}/{}?occurrence={second}&scope=one", made.id()), without_ben).await.is_ok();
        people.carry_the_mail().await;
        assert_eq!(days(&ben.get(&view).await.is_ok()), ["2026-11-02", "2026-11-16"]);
        assert_eq!(days(&anna.get(&view).await.is_ok()), ["2026-11-02", "2026-11-09", "2026-11-16"]);
    }

    async fn declining_one_day_of_a_series_keeps_the_others(store) {
        let people = Colleagues::new(store).await;
        let (anna, ben) = (&people.rig.anna, &people.ben);
        let guests = json!([{ "address": BEN }]);
        let weekly = meeting(json!({ "recurrence": "FREQ=WEEKLY;COUNT=3", "attendees": guests }));
        let made = people.accepted_by_ben(weekly).await;
        let view = format!("{EVENTS}{NOVEMBER}");
        let second = text_of(&anna.get(&view).await.is_ok().items()[1]["occurrence"]).to_owned();
        let day = format!("{EVENTS}/{}?occurrence={second}", made.id());
        let moved = meeting(json!({ "start": "2026-11-10T09:00", "end": "2026-11-10T10:00", "attendees": guests }));
        anna.put(&format!("{day}&scope=one"), moved).await.is_ok();
        people.carry_the_mail().await;
        assert_eq!(days(&ben.get(&view).await.is_ok()), ["2026-11-02", "2026-11-10", "2026-11-16"]);

        people.ben_answers("declined").await;
        assert_eq!(days(&ben.get(&view).await.is_ok()), ["2026-11-02", "2026-11-16"]);
        let answer_on = |event: &Answer| one_with(&event["attendees"], "address", BEN)["answer"].clone();
        assert_eq!(answer_on(&anna.get(&day).await.is_ok()), json!("declined"));
        assert_eq!(answer_on(&anna.get(&format!("{EVENTS}/{}", made.id())).await.is_ok()), json!("accepted"));
    }

    async fn an_invitation_travels_as_mail_and_the_answer_comes_back(store) {
        let people = Colleagues::new(store).await;
        let (anna, ben) = (&people.rig.anna, &people.ben);
        let invited = meeting(json!({ "attendees": [{ "address": BEN }, { "address": LAN }] }));
        let made = anna.post(EVENTS, invited.clone()).await.is_created();
        assert_eq!((&made["isOrganizer"], &made["organizer"]["address"]), (&json!(true), &json!(ANNA)));
        people.carry_the_mail().await;

        let message = people.newest_of_ben().await;
        let path = people.invitation_path(&message);
        let shown = ben.get(&path).await.is_ok();
        assert_eq!((shown.string("method"), &shown["canAnswer"]), ("request", &json!(true)));
        assert_eq!((&shown["event"]["summary"], &shown["myAnswer"]), (&json!("Planning"), &Value::Null));
        assert!(ben.post(&path, json!({ "answer": "accepted" })).await.status.is_success());
        let of_ben = ben.get(&format!("{EVENTS}{NOVEMBER}")).await.is_ok();
        assert_eq!(only(of_ben.items().to_vec())["myAnswer"], json!("accepted"));
        people.carry_the_mail().await;
        let event = anna.get(&format!("{EVENTS}/{}", made.id())).await.is_ok();
        assert_eq!(one_with(&event["attendees"], "address", BEN)["answer"], json!("accepted"));
        assert_ne!(one_with(&event["attendees"], "address", LAN)["answer"], json!("accepted"));

        let moved = meeting(json!({ "start": "2026-11-04T09:00", "end": "2026-11-04T10:00",
            "attendees": [{ "address": BEN }] }));
        anna.put(&format!("{EVENTS}/{}", made.id()), moved).await.is_ok();
        people.carry_the_mail().await;
        let update = people.invitation_path(&people.newest_of_ben().await);
        assert!(ben.post(&update, json!({ "answer": "tentative" })).await.status.is_success());
        assert_eq!(days(&ben.get(&format!("{EVENTS}{NOVEMBER}")).await.is_ok()), ["2026-11-04"]);
        assert_eq!(ben.get(&path).await.is_ok()["isOutdated"], json!(true));

        anna.delete(&format!("{EVENTS}/{}", made.id())).await.has_no_content();
        people.carry_the_mail().await;
        let cancelled = ben.get(&people.invitation_path(&people.newest_of_ben().await)).await.is_ok();
        assert_eq!((cancelled.string("method"), &cancelled["canAnswer"]), ("cancel", &json!(false)));
    }

    async fn colleagues_see_when_somebody_is_busy_but_not_with_what(store) {
        let people = Colleagues::new(store).await;
        people.ben.post(EVENTS, meeting(json!({ "summary": "Secret" }))).await.is_created();
        let free = meeting(json!({ "start": "2026-11-05T09:00", "end": "2026-11-05T10:00", "isFree": true }));
        people.ben.post(EVENTS, free).await.is_created();
        let asked = format!("/api/v1/mail/free-busy{NOVEMBER}&addresses={BEN},{LAN},carl@globex.test");
        let answer = people.rig.anna.get(&asked).await.is_ok();
        let of_ben = one_with(&answer["items"], "address", BEN);
        let busy = items_of(&of_ben["busy"]);
        assert_eq!((busy.len(), &busy[0]["startsAt"]), (1, &json!("2026-11-02T08:00:00.000Z")));
        assert!(!answer.text().contains("Secret"));
        for stranger in [LAN, "carl@globex.test"] {
            assert_eq!(one_with(&answer["items"], "address", stranger)["isKnown"], json!(false));
        }
    }

    async fn a_calendar_is_shared_for_reading_or_for_changing(store) {
        let people = Colleagues::new(store).await;
        let (anna, ben) = (&people.rig.anna, &people.ben);
        let calendar = first_id(&anna.get(CALENDARS).await.is_ok());
        let (path, sharing) = (format!("{CALENDARS}/{calendar}"), format!("{SHARING}/{calendar}"));
        let event = anna.post(EVENTS, meeting(json!({}))).await.is_created().id();
        let secret = json!({ "summary": "Doctor", "isPrivate": true });
        let secret = anna.post(EVENTS, meeting(secret)).await.is_created().id();
        let [event_path, secret_path] = [&event, &secret].map(|id| format!("{EVENTS}/{id}"));
        ben.get(&sharing).await.is_problem(ErrorCode::NotFound);
        ben.get(&event_path).await.is_problem(ErrorCode::NotFound);
        for stranger in ["carl@globex.test", ANNA, LAN] {
            anna.put(&sharing, json!({ "people": [{ "address": stranger }] })).await.is_invalid(&["people[0]"]);
        }

        let shared = anna.put(&sharing, json!({ "people": [{ "address": BEN }] })).await.is_ok();
        let with = only(items_of(&shared["people"]).to_vec());
        assert_eq!((&with["name"], &with["canWrite"]), (&json!("ben"), &json!(false)));
        assert_eq!(one_with(&anna.get(CALENDARS).await.is_ok()["items"], "id", &calendar)["sharedWith"], json!(1));
        let calendars = ben.get(CALENDARS).await.is_ok();
        assert_eq!(calendars.items().len(), 2);
        let seen = one_with(&calendars["items"], "id", &calendar);
        assert_eq!((&seen["access"], &seen["owner"]), (&json!("read"), &json!("anna")));
        let view = ben.get(&format!("{EVENTS}{NOVEMBER}")).await.is_ok();
        let open = one_with(&view["items"], "eventId", &event);
        assert_eq!((&open["summary"], &open["isOwn"], &open["mayOpen"]), (&json!("Planning"), &json!(false), &json!(true)));
        let closed = one_with(&view["items"], "eventId", &secret);
        assert_eq!((&closed["summary"], &closed["mayOpen"]), (&Value::Null, &json!(false)));
        assert!(!view.text().contains("Doctor"));
        assert!(!ben.get(&format!("{path}/export")).await.is_ok().text().contains("Doctor"));
        ben.get(&secret_path).await.is_problem(ErrorCode::NotFound);

        let into = meeting(json!({ "calendarId": calendar, "summary": "From Ben" }));
        let moved = meeting(json!({ "summary": "Moved" }));
        for answer in [
            ben.put(&event_path, moved.clone()).await,
            ben.delete(&event_path).await,
            ben.post(EVENTS, into.clone()).await,
        ] {
            has_reason(answer, ErrorCode::Forbidden, "read_only");
        }
        for answer in [
            ben.get(&sharing).await,
            ben.put(&sharing, json!({ "people": [] })).await,
            ben.patch(&path, json!({ "name": "Mine" })).await,
            ben.delete(&path).await,
        ] {
            has_reason(answer, ErrorCode::Forbidden, "not_the_owner");
        }

        let may_change = json!({ "people": [{ "userId": with["userId"], "canWrite": true }] });
        anna.put(&sharing, may_change).await.is_ok();
        ben.put(&event_path, moved.clone()).await.is_ok();
        assert_eq!(anna.get(&event_path).await.is_ok()["summary"], json!("Moved"));
        ben.post(EVENTS, into).await.is_created();
        ben.delete(&secret_path).await.is_problem(ErrorCode::NotFound);
        let invited = meeting(json!({ "attendees": [{ "address": LAN }] }));
        let invited = anna.post(EVENTS, invited).await.is_created().id();
        has_reason(ben.put(&format!("{EVENTS}/{invited}"), moved).await, ErrorCode::Forbidden, "organizer_only");
        let free = anna.get(&format!("/api/v1/mail/free-busy{NOVEMBER}&addresses={BEN}")).await.is_ok();
        assert!(items_of(&free.items()[0]["busy"]).is_empty(), "the calendar of somebody else makes nobody busy");

        has_reason(anna.delete(&sharing).await, ErrorCode::Conflict, "own_collection");
        ben.delete(&sharing).await.has_no_content();
        assert_eq!(ben.get(CALENDARS).await.is_ok().items().len(), 1);
        ben.get(&event_path).await.is_problem(ErrorCode::NotFound);
        assert!(items_of(&anna.get(&sharing).await.is_ok()["people"]).is_empty());
    }

    async fn an_address_book_is_shared_with_a_colleague(store) {
        let people = Colleagues::new(store).await;
        let (anna, ben) = (&people.rig.anna, &people.ben);
        let book = first_id(&anna.get(ADDRESS_BOOKS).await.is_ok());
        let contact = |name: &str| json!({ "name": name, "emails": [{ "value": LAN, "kind": "work" }] });
        let path = format!("{CONTACTS}/{}", anna.post(CONTACTS, contact("Lan")).await.is_created().id());
        assert!(ben.get(CONTACTS).await.is_ok().items().is_empty());

        let sharing = format!("{SHARING}/{book}");
        anna.put(&sharing, json!({ "people": [{ "address": BEN }] })).await.is_ok();
        let seen = only(ben.get(CONTACTS).await.is_ok().items().to_vec());
        assert_eq!((&seen["name"], &seen["owner"], &seen["mayChange"]), (&json!("Lan"), &json!("anna"), &json!(false)));
        has_reason(ben.put(&path, contact("Lan Ngo")).await, ErrorCode::Forbidden, "read_only");
        has_reason(ben.delete(&path).await, ErrorCode::Forbidden, "read_only");
        anna.put(&sharing, json!({ "people": [{ "address": BEN, "canWrite": true }] })).await.is_ok();
        ben.put(&path, contact("Lan Ngo")).await.is_ok();
        let own = anna.get(&path).await.is_ok();
        assert_eq!((&own["name"], &own["owner"], &own["mayChange"]), (&json!("Lan Ngo"), &Value::Null, &json!(true)));
        assert_eq!(ben.get(ADDRESS_BOOKS).await.is_ok().items().len(), 2);
        anna.put(&sharing, json!({ "people": [] })).await.is_ok();
        assert!(ben.get(CONTACTS).await.is_ok().items().is_empty());
    }

    async fn contacts_are_kept_found_and_exchanged_as_cards(store) {
        let rig = MailRig::new(store).await;
        let contact = json!({
            "name": "Lan Ngô", "organization": "Customer",
            "emails": [{ "value": LAN, "kind": "work" }], "phones": [{ "value": "+84 1", "kind": "cell" }],
        });
        let made = rig.anna.post(CONTACTS, contact).await.is_created();
        assert_eq!((made.string("name"), &made["emails"][0]["value"]), ("Lan Ngô", &json!(LAN)));
        let found = rig.anna.get(&format!("{CONTACTS}?q=customer")).await.is_ok();
        assert_eq!(texts_of(found.items(), "name"), ["Lan Ngô"]);
        assert!(rig.anna.get(&format!("{CONTACTS}?q=nobody")).await.is_ok().items().is_empty());
        let suggested = rig.get("/contacts?q=lan").await.is_ok();
        assert!(texts_of(suggested.items(), "address").contains(&LAN));

        let export = rig.anna.get(&format!("{CONTACTS}/export")).await.is_ok();
        assert!(export.text().contains("BEGIN:VCARD") && export.text().contains("Lan Ng"));
        let cards = Bytes::from("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Bob\r\nEMAIL:bob@x.example\r\nEND:VCARD\r\n");
        let imported = rig.anna.send(Method::POST, &format!("{CONTACTS}/import"), Some("text/vcard"), cards).await;
        assert_eq!(imported.is_ok()["imported"], json!(1));
        let path = format!("{CONTACTS}/{}", made.id());
        let reader = rig.member("reader", MailboxPermission::Read).await;
        reader.get(&path).await.is_problem(ErrorCode::NotFound);
        let changed = json!({ "name": "Lan", "emails": [{ "value": LAN, "kind": null }] });
        assert_eq!(rig.anna.put(&path, changed).await.is_ok()["organization"], Value::Null);
        rig.anna.delete(&path).await.has_no_content();
        assert_eq!(texts_of(rig.anna.get(CONTACTS).await.is_ok().items(), "name"), ["Bob"]);
    }

    async fn the_directory_shows_people_and_groups_of_the_company(store) {
        let people = Colleagues::new(store).await;
        let group = json!({ "address": "team@example.com", "name": "The team" });
        people.rig.signed_in("alice").await.post("/api/v1/groups", group).await.is_created();
        people.rig.open_mailbox(&people.rig.globex, "carl@globex.test", &[]).await;
        let all = people.rig.anna.get("/api/v1/mail/directory").await.is_ok();
        let mut addresses = texts_of(all.items(), "address");
        addresses.sort_unstable();
        assert_eq!(addresses, [ANNA, BEN, "team@example.com"]);
        assert_eq!(one_with(&all["items"], "address", "team@example.com")["isGroup"], json!(true));
        let found = people.rig.anna.get("/api/v1/mail/directory?q=ben").await.is_ok();
        assert_eq!(texts_of(found.items(), "address"), [BEN]);
    }
}

on_sqlite_store! {
    async fn calendars_have_names_colors_and_files(store) {
        let rig = MailRig::new(store).await;
        let made = rig.anna.post(CALENDARS, json!({ "name": "Holidays", "color": "red" })).await.is_created();
        rig.anna.post(CALENDARS, json!({ "name": "", "color": "red" })).await.is_problem(ErrorCode::ValidationFailed);
        let path = format!("{CALENDARS}/{}", made.id());
        assert_eq!(rig.anna.patch(&path, json!({ "name": "Days off" })).await.is_ok()["color"], json!("red"));
        let file = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:x\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTAMP:20260101T000000Z\r\n\
            DTSTART;VALUE=DATE:20261120\r\nSUMMARY:Day off\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let import = |content: &'static str| {
            let path = format!("{path}/import");
            let anna = rig.anna.clone();
            async move { anna.send(Method::POST, &path, Some("text/calendar"), Bytes::from(content)).await }
        };
        assert_eq!(import(file).await.is_ok()["imported"], json!(1));
        import("no calendar").await.is_problem(ErrorCode::ValidationFailed);
        let seen = rig.anna.get(&format!("{EVENTS}{NOVEMBER}")).await.is_ok();
        let day = &seen.items()[0];
        assert_eq!((&day["isAllDay"], &day["start"], &day["end"]), (&json!(true), &json!("2026-11-20"), &json!("2026-11-21")));
        assert!(rig.anna.get(&format!("{path}/export")).await.is_ok().text().contains("SUMMARY:Day off"));
        rig.anna.delete(&path).await.has_no_content();
        assert!(rig.anna.get(&format!("{EVENTS}{NOVEMBER}")).await.is_ok().items().is_empty());
    }

    async fn unusable_events_are_refused(store) {
        let rig = MailRig::new(store).await;
        for (members, fields) in [
            (json!({ "end": "2026-11-02T08:00" }), ["end"]),
            (json!({ "start": "tomorrow" }), ["start"]),
            (json!({ "timeZone": "Mars/Base" }), ["timeZone"]),
            (json!({ "recurrence": "EVERY DAY" }), ["recurrence"]),
        ] {
            let refused = rig.anna.post(EVENTS, meeting(members.clone())).await.is_problem(ErrorCode::ValidationFailed);
            assert!(refused.fields().iter().any(|field| field.starts_with(fields[0])), "{members}: {refused:?}");
        }
        let year = "?from=2026-01-01T00:00:00Z&to=2027-12-31T00:00:00Z";
        rig.anna.get(&format!("{EVENTS}{year}")).await.is_problem(ErrorCode::ValidationFailed);
        rig.signed_in("root").await.get(CALENDARS).await.is_problem(ErrorCode::Forbidden);
        let message = rig.received(&crate::api_mail::letter("one", "x")).await;
        rig.anna.get(&rig.message_path(&message, "/invitation")).await.is_problem(ErrorCode::NotFound);
        let unsubscribe = rig.anna.post_nothing(&rig.message_path(&message, "/unsubscribe")).await;
        has_reason(unsubscribe, ErrorCode::Conflict, "not_one_click");
    }
}
