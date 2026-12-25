use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use eggmail_core::ids;
use eggmail_dav::{DAV, Element};
use eggmail_storage::records::{DashboardRole, MailboxPermission};
use http::{Method, StatusCode};
use serde_json::json;

use crate::api_mail::{ANNA, MailRig};
use crate::api_rig::{Answer, Client, MAX_FAILED_SIGN_INS, texts_of};
use crate::stores::TestStore;

const ANNA_IN_PATH: &str = "anna%40example.com";
const EVENTS: &str = "/api/v1/mail/calendar-events?from=2026-11-01T00:00:00Z&to=2026-12-01T00:00:00Z";
const EVERYTHING: &str = "<d:propfind xmlns:d=\"DAV:\"><d:allprop/></d:propfind>";
const EVENT: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Phone//EN\r\nBEGIN:VEVENT\r\nUID:from-the-phone\r\n\
    DTSTAMP:20261001T000000Z\r\nDTSTART:20261102T080000Z\r\nDTEND:20261102T090000Z\r\nSUMMARY:Dentist\r\n\
    X-PHONE:kept\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

const SECRET: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Phone//EN\r\nBEGIN:VEVENT\r\nUID:secret\r\n\
    DTSTAMP:20261001T000000Z\r\nDTSTART:20261103T080000Z\r\nDTEND:20261103T090000Z\r\nSUMMARY:Interview\r\n\
    CLASS:PRIVATE\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
const DAILY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Phone//EN\r\nBEGIN:VEVENT\r\nUID:daily\r\n\
    DTSTAMP:20261001T000000Z\r\nDTSTART:20261101T080000Z\r\nDTEND:20261101T081500Z\r\nSUMMARY:Standup\r\n\
    RRULE:FREQ=DAILY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
const BEN: &str = "ben@example.com";
const BEN_IN_PATH: &str = "ben%40example.com";

struct Phone {
    rig: MailRig,
    client: Client,
    calendar: String,
    book: String,
}

impl Phone {
    async fn new(store: TestStore) -> Self {
        let rig = MailRig::new(store).await;
        let password = rig.add_app_password(&rig.user("anna").await).await;
        let client = rig.anonymous().with("Authorization", &basic(ANNA, &password));
        let first = |answer: Answer| answer.is_ok().items()[0]["id"].as_str().expect("an id").to_owned();
        let calendar = first(rig.anna.get("/api/v1/mail/calendars").await);
        let calendar = format!("/dav/calendars/{ANNA_IN_PATH}/{calendar}/");
        let home = client.asks("PROPFIND", &format!("/dav/contacts/{ANNA}/"), EVERYTHING).await;
        let book = addresses_in(&home)
            .into_iter()
            .find(|address| address.trim_end_matches('/').rsplit('/').next().is_some_and(|last| last.len() == 32));
        Self { client, calendar, book: book.expect("a book of contacts"), rig }
    }

    async fn of_ben(&self) -> Client {
        let ben = self.rig.add_user("ben", DashboardRole::Member, Some(&self.rig.acme)).await;
        let mailbox = self.rig.open_mailbox(&self.rig.acme, BEN, &[]).await;
        self.rig.permit(&ben, &mailbox, MailboxPermission::Manage).await;
        let password = self.rig.add_app_password(&ben).await;
        self.rig.anonymous().with("Authorization", &basic(BEN, &password))
    }

    async fn share(&self, can_write: bool) {
        let id = self.calendar.trim_end_matches('/').rsplit('/').next().expect("an id");
        let people = json!({ "people": [{ "address": BEN, "canWrite": can_write }] });
        self.rig.anna.put(&format!("/api/v1/mail/sharing/{id}"), people).await.is_ok();
    }

    async fn sync(&self, token: &str) -> (Vec<String>, String, Answer) {
        let body = format!(
            "<d:sync-collection xmlns:d=\"DAV:\"><d:sync-token>{token}</d:sync-token><d:sync-level>1</d:sync-level>\
             <d:prop><d:getetag/></d:prop></d:sync-collection>"
        );
        let answer = self.client.asks("REPORT", &self.calendar, &body).await;
        let token = document_of(&answer).child(DAV, "sync-token").expect("a token").text.clone();
        (addresses_in(&answer), token, answer)
    }
}

impl Client {
    async fn asks(&self, method: &str, path: &str, body: &str) -> Answer {
        let method = Method::from_bytes(method.as_bytes()).expect("a method");
        let answer = self.send(method, path, Some("application/xml"), Bytes::from(body.to_owned())).await;
        answer.has_status(StatusCode::MULTI_STATUS)
    }

    async fn puts(&self, path: &str, content: &'static str) -> Answer {
        self.send(Method::PUT, path, Some("text/calendar"), Bytes::from(content)).await
    }
}

fn basic(name: &str, password: &str) -> String {
    format!("Basic {}", STANDARD.encode(format!("{name}:{password}")))
}

fn document_of(answer: &Answer) -> Element {
    Element::parse(&answer.body).unwrap_or_else(|error| panic!("{error}: {}", answer.text()))
}

fn addresses_in(answer: &Answer) -> Vec<String> {
    let document = document_of(answer);
    let responses = document.children.iter().filter(|child| child.name.is(DAV, "response"));
    responses.filter_map(|response| Some(response.child(DAV, "href")?.text.clone())).collect()
}

on_both_stores! {
    async fn a_phone_finds_the_calendars_by_itself(store) {
        let phone = Phone::new(store).await;
        let moved = phone.rig.anonymous().get("/.well-known/caldav").await.has_status(StatusCode::MOVED_PERMANENTLY);
        assert_eq!(moved.header("Location"), Some("/dav/"));
        let asked = "<d:propfind xmlns:d=\"DAV:\"><d:prop><d:current-user-principal/></d:prop></d:propfind>";
        let root = phone.client.asks("PROPFIND", "/dav/", asked).await;
        assert!(root.text().contains(&format!("/dav/principals/{ANNA_IN_PATH}/")), "{}", root.text());
        let home = "<d:propfind xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:prop>\
            <c:calendar-home-set/></d:prop></d:propfind>";
        let principal = phone.client.asks("PROPFIND", &format!("/dav/principals/{ANNA_IN_PATH}/"), home).await;
        assert!(principal.text().contains(&format!("/dav/calendars/{ANNA_IN_PATH}/")), "{}", principal.text());
        let calendars = phone.client.asks("PROPFIND", &format!("/dav/calendars/{ANNA_IN_PATH}/"), EVERYTHING).await;
        assert!(addresses_in(&calendars).contains(&phone.calendar), "{:?}", addresses_in(&calendars));
    }

    async fn an_event_of_the_phone_is_seen_in_the_webmail_and_back(store) {
        let phone = Phone::new(store).await;
        let path = format!("{}phone-1.ics", phone.calendar);
        let made = phone.client.puts(&path, EVENT).await.is_created();
        let tag = made.header("ETag").expect("a tag").to_owned();
        let anna = &phone.rig.anna;
        let seen = anna.get(EVENTS).await.is_ok();
        assert_eq!(texts_of(seen.items(), "summary"), ["Dentist"]);
        assert_eq!(phone.client.get(&path).await.is_ok().text(), EVENT, "what the phone wrote is kept as it is");
        let (first, token, _) = phone.sync("").await;
        assert_eq!(first, std::slice::from_ref(&path));

        let event = seen.items()[0]["eventId"].as_str().expect("an id");
        let changed = json!({ "summary": "Doctor", "start": "2026-11-02T08:00", "end": "2026-11-02T09:00", "timeZone": "UTC" });
        anna.put(&format!("/api/v1/mail/calendar-events/{event}"), changed).await.is_ok();
        let content = phone.client.get(&path).await.is_ok();
        assert!(content.text().contains("SUMMARY:Doctor") && content.text().contains("X-PHONE:kept"), "{content:?}");
        let (changes, token, _) = phone.sync(&token).await;
        assert_eq!(changes, std::slice::from_ref(&path));
        assert!(phone.sync(&token).await.0.is_empty());

        let old = phone.client.clone().with("If-Match", &tag);
        old.puts(&path, EVENT).await.has_status(StatusCode::PRECONDITION_FAILED);
        let new = phone.client.clone().with("If-None-Match", "*");
        new.puts(&path, EVENT).await.has_status(StatusCode::PRECONDITION_FAILED);
        phone.client.delete(&path).await.has_no_content();
        let (gone, _, answer) = phone.sync(&token).await;
        assert_eq!(gone, [path]);
        assert!(answer.text().contains("404"));
        assert!(anna.get(EVENTS).await.is_ok().items().is_empty());
    }

    async fn a_range_and_a_list_are_answered(store) {
        let phone = Phone::new(store).await;
        let path = format!("{}phone-1.ics", phone.calendar);
        phone.client.puts(&path, EVENT).await.is_created();
        let query = |start: &str, end: &str| format!(
            "<c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:prop><c:calendar-data/>\
             </d:prop><c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VEVENT\">\
             <c:time-range start=\"{start}\" end=\"{end}\"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"
        );
        let inside = query("20261101T000000Z", "20261201T000000Z");
        let found = phone.client.asks("REPORT", &phone.calendar, &inside).await;
        assert!(found.text().contains("SUMMARY:Dentist"), "{}", found.text());
        let outside = query("20270101T000000Z", "20270201T000000Z");
        assert!(addresses_in(&phone.client.asks("REPORT", &phone.calendar, &outside).await).is_empty());

        let missing = format!("{}missing.ics", phone.calendar);
        let list = format!(
            "<c:calendar-multiget xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:prop><d:getetag/></d:prop>\
             <d:href>{path}</d:href><d:href>{missing}</d:href></c:calendar-multiget>"
        );
        let answer = phone.client.asks("REPORT", &phone.calendar, &list).await;
        assert_eq!(addresses_in(&answer), [path, missing]);
    }

    async fn a_series_is_found_in_a_range_that_starts_after_one_of_its_days(store) {
        let phone = Phone::new(store).await;
        phone.client.puts(&format!("{}phone-2.ics", phone.calendar), DAILY).await.is_created();
        let query = "<c:calendar-query xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:prop><c:calendar-data/>\
             </d:prop><c:filter><c:comp-filter name=\"VCALENDAR\"><c:comp-filter name=\"VEVENT\">\
             <c:time-range start=\"20261110T000000Z\" end=\"20261111T000000Z\"/></c:comp-filter></c:comp-filter>\
             </c:filter></c:calendar-query>";
        let found = phone.client.asks("REPORT", &phone.calendar, query).await;
        assert!(found.text().contains("SUMMARY:Standup"), "{}", found.text());
    }

    async fn contacts_and_the_people_of_the_company_are_shared_with_the_phone(store) {
        const CARD: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:card-1\r\nFN:Lan\r\nN:Lan;;;;\r\n\
            EMAIL:lan@customer.example\r\nEND:VCARD\r\n";
        let phone = Phone::new(store).await;
        phone.client.puts(&format!("{}card-1.vcf", phone.book), CARD).await.is_created();
        let contacts = phone.rig.anna.get("/api/v1/mail/contacts").await.is_ok();
        assert_eq!(texts_of(contacts.items(), "name"), ["Lan"]);
        phone.rig.open_mailbox(&phone.rig.acme, "ben@example.com", &[]).await;
        let home = phone.client.asks("PROPFIND", &format!("/dav/contacts/{ANNA}/"), EVERYTHING).await;
        let company = addresses_in(&home).into_iter().find(|address| address.trim_end_matches('/').ends_with("company"));
        let company = company.expect("the people of the company");
        let people = phone.client.asks("PROPFIND", &company, EVERYTHING).await;
        assert!(addresses_in(&people).len() >= 3, "{:?}", addresses_in(&people));
        let written = phone.client.puts(&format!("{company}new.vcf"), CARD).await;
        assert!(written.status.is_client_error(), "{written:?}");
    }

    async fn a_shared_calendar_is_on_the_phone_of_a_colleague(store) {
        let phone = Phone::new(store).await;
        phone.client.puts(&format!("{}phone-1.ics", phone.calendar), EVENT).await.is_created();
        phone.client.puts(&format!("{}secret.ics", phone.calendar), SECRET).await.is_created();
        let ben = phone.of_ben().await;
        phone.share(false).await;
        let calendar = phone.calendar.replace(ANNA_IN_PATH, BEN_IN_PATH);
        let (event, secret) = (format!("{calendar}phone-1.ics"), format!("{calendar}secret.ics"));
        let home = ben.asks("PROPFIND", &format!("/dav/calendars/{BEN_IN_PATH}/"), EVERYTHING).await;
        assert!(addresses_in(&home).contains(&calendar), "{:?}", addresses_in(&home));
        assert!(home.text().contains("(anna)"), "whose it is: {}", home.text());
        let inside = ben.asks("PROPFIND", &calendar, EVERYTHING).await;
        assert!(addresses_in(&inside).contains(&event) && !addresses_in(&inside).contains(&secret));
        assert!(ben.get(&event).await.is_ok().text().contains("SUMMARY:Dentist"));
        ben.get(&secret).await.has_status(StatusCode::NOT_FOUND);
        ben.puts(&event, EVENT).await.has_status(StatusCode::FORBIDDEN);
        ben.delete(&event).await.has_status(StatusCode::FORBIDDEN);

        phone.share(true).await;
        assert!(ben.puts(&event, EVENT).await.status.is_success());
        ben.puts(&secret, SECRET).await.has_status(StatusCode::FORBIDDEN);
        ben.delete(&secret).await.has_status(StatusCode::FORBIDDEN);
        ben.delete(&event).await.has_no_content();
        ben.delete(&calendar).await.has_no_content();
        ben.get(&event).await.has_status(StatusCode::NOT_FOUND);
        phone.client.get(&format!("{}secret.ics", phone.calendar)).await.is_ok();
    }

    async fn only_an_app_password_of_the_owner_opens_the_door(store) {
        let phone = Phone::new(store).await;
        let anybody = phone.rig.anonymous();
        let asked = anybody.get("/dav/").await.has_status(StatusCode::UNAUTHORIZED);
        assert!(asked.header("WWW-Authenticate").is_some_and(|scheme| scheme.starts_with("Basic")));
        let ben = phone.of_ben().await;
        ben.get(&phone.calendar).await.has_status(StatusCode::FORBIDDEN);
        let own = phone.calendar.replace(ANNA_IN_PATH, BEN_IN_PATH);
        ben.send(Method::PUT, &format!("{own}x.ics"), Some("text/calendar"), Bytes::from(EVENT)).await
            .has_status(StatusCode::NOT_FOUND);

        phone.rig.revoke_app_passwords("anna").await;
        phone.client.get("/dav/").await.has_status(StatusCode::UNAUTHORIZED);
        let guess = anybody.with("Authorization", &basic(BEN, "guess"));
        for _ in 0..MAX_FAILED_SIGN_INS {
            guess.get("/dav/").await.has_status(StatusCode::UNAUTHORIZED);
        }
        ben.get("/dav/").await.has_status(StatusCode::TOO_MANY_REQUESTS);
    }

    async fn the_policy_of_the_company_closes_the_door_for_programs(store) {
        let phone = Phone::new(store).await;
        phone.client.get("/dav/").await.is_ok();
        let policy = json!({ "allowsAppPasswords": false });
        phone.rig.signed_in("alice").await.patch("/api/v1/policy", policy).await.is_ok();
        phone.client.get("/dav/").await.has_status(StatusCode::UNAUTHORIZED);
    }
}

on_sqlite_store! {
    async fn a_phone_makes_names_and_removes_a_calendar(store) {
        let phone = Phone::new(store).await;
        let id = ids::compact(ids::new_id());
        let path = format!("/dav/calendars/{ANNA_IN_PATH}/{id}/");
        let body = "<c:mkcalendar xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:caldav\"><d:set><d:prop>\
            <d:displayname>Sport</d:displayname></d:prop></d:set></c:mkcalendar>";
        let make = Method::from_bytes(b"MKCALENDAR").expect("a method");
        let made = phone.client.send(make, &path, Some("application/xml"), Bytes::from(body)).await;
        made.is_created();
        let rename = "<d:propertyupdate xmlns:d=\"DAV:\"><d:set><d:prop><d:displayname>Running</d:displayname>\
            <d:resourcetype/></d:prop></d:set></d:propertyupdate>";
        let answer = phone.client.asks("PROPPATCH", &path, rename).await;
        assert!(answer.text().contains("403") && answer.text().contains("200"), "{}", answer.text());
        let calendars = phone.rig.anna.get("/api/v1/mail/calendars").await.is_ok();
        assert!(texts_of(calendars.items(), "name").contains(&"Running"));
        phone.client.delete(&path).await.has_no_content();
        assert_eq!(phone.rig.anna.get("/api/v1/mail/calendars").await.is_ok().items().len(), 1);
    }

    async fn hostile_questions_are_refused(store) {
        let phone = Phone::new(store).await;
        let find = || Method::from_bytes(b"PROPFIND").expect("a method");
        for body in ["<d:propfind", "<!DOCTYPE x [<!ENTITY a \"b\">]><d:propfind xmlns:d=\"DAV:\"/>", "<other/>"] {
            let answer = phone.client.send(find(), "/dav/", Some("application/xml"), Bytes::from(body)).await;
            answer.has_status(StatusCode::BAD_REQUEST);
        }
        let no_event = phone.client.puts(&format!("{}x.ics", phone.calendar), "no calendar").await;
        assert!(no_event.status.is_client_error());
        let other = phone.client.send(Method::POST, "/dav/", None, Bytes::new()).await;
        other.has_status(StatusCode::METHOD_NOT_ALLOWED);
        phone.client.get("/dav/calendars/bob@globex.test/").await.has_status(StatusCode::FORBIDDEN);
    }
}
