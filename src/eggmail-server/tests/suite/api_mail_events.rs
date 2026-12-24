use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{MailboxMember, MailboxPermission};
use http::{Method, Response, StatusCode};
use http_body_util::BodyExt as _;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::action_rig::eventually;
use crate::api_mail::{MailRig, letter};
use crate::api_rig::{Client, items_of, texts_of};
use crate::stores::{HOUR, START};

const EVENTS: &str = "/api/v1/mail/events";
const LONGEST_WAIT: Duration = Duration::from_secs(20);
const MAX_STREAMS: usize = 20;

struct EventStream {
    body: Body,
}

#[derive(Debug, PartialEq)]
struct Event {
    name: String,
    mailboxes: Value,
}

impl Client {
    async fn followed(&self) -> Response<Body> {
        self.response(Method::GET, EVENTS, None, Bytes::new()).await
    }

    async fn follow(&self) -> (EventStream, Event) {
        let response = self.followed().await;
        assert_eq!(response.status(), StatusCode::OK);
        let mut stream = EventStream { body: response.into_body() };
        let first = stream.next().await.expect("a stream begins with the mailboxes");
        assert_eq!(first.name, "mailboxes");
        (stream, first)
    }
}

impl EventStream {
    async fn text(&mut self) -> Option<String> {
        let frame = tokio::time::timeout(LONGEST_WAIT, self.body.frame()).await.expect("the stream goes on or ends")?;
        let bytes = frame.expect("the stream is readable").into_data().expect("the stream has no trailers");
        Some(String::from_utf8(bytes.to_vec()).expect("events are UTF-8"))
    }

    async fn next(&mut self) -> Option<Event> {
        loop {
            let text = self.text().await?;
            assert!(text.ends_with("\n\n"), "{text:?}");
            let line = |name: &str| text.lines().find_map(|line| line.strip_prefix(name).map(str::to_owned));
            if let Some(name) = line("event: ") {
                let data = line("data: ").expect("an event has data");
                let data: Value = serde_json::from_str(&data).expect("the data is JSON");
                return Some(Event { name, mailboxes: data["mailboxes"].clone() });
            }

            assert_eq!(text, ":\n\n", "a sign of life is a comment");
        }
    }

    async fn has_ended(&mut self) -> bool {
        self.next().await.is_none()
    }
}

impl MailRig {
    async fn look(&self) {
        self.server.mail_watch.look().await.expect("the mailboxes are readable");
    }

    async fn set_member(&self, name: &str, mailbox_id: Uuid) {
        let user_id = self.user(name).await.id;
        let member = MailboxMember { mailbox_id, user_id, permission: MailboxPermission::Read, created_at: START };
        self.config.set_mailbox_member(&member).await.expect("the member is saved");
    }
}

on_both_stores! {
    async fn new_mail_is_announced_to_everyone_who_follows_the_mailbox(store) {
        let rig = MailRig::new(store).await;
        let carl = rig.member("carl", MailboxPermission::Read).await;
        let (mut hers, first) = rig.anna.follow().await;
        let (mut his, _) = carl.follow().await;
        let own = rig.get("").await.is_ok();
        assert_eq!(first.mailboxes, json!([{ "id": own["id"], "changeSequence": own["changeSequence"] }]));

        rig.received(&letter("one", "first")).await;
        rig.look().await;
        let latest = rig.get("").await.is_ok();
        assert_ne!(latest["changeSequence"], own["changeSequence"]);
        let mailboxes = json!([{ "id": own["id"], "changeSequence": latest["changeSequence"] }]);
        let expected = Event { name: "changed".to_owned(), mailboxes };
        assert_eq!(hers.next().await.as_ref(), Some(&expected));
        assert_eq!(his.next().await, Some(expected));
    }

    async fn a_stream_is_not_held_back_by_a_proxy(store) {
        let rig = MailRig::new(store).await;
        let response = rig.anna.followed().await;
        for (name, value) in [
            ("Content-Type", "text/event-stream"),
            ("X-Accel-Buffering", "no"),
            ("Cache-Control", "no-store"),
        ] {
            assert_eq!(response.headers()[name], value, "{name}");
        }

        let mut stream = EventStream { body: response.into_body() };
        let first = stream.text().await.expect("the stream begins");
        assert!(first.starts_with("retry: 5000\nevent: mailboxes\ndata: {"), "{first:?}");
        assert_eq!(stream.text().await.as_deref(), Some(":\n\n"), "an idle stream shows that it lives");
    }

    async fn a_stream_follows_the_mailboxes_a_person_gets_and_loses(store) {
        let rig = MailRig::new(store).await;
        let (mut stream, _) = rig.anna.follow().await;
        let sales = rig.open_mailbox(&rig.acme, "sales@example.com", &[]).await;
        rig.set_member("anna", sales.id).await;
        let event = stream.next().await.expect("the stream goes on");
        assert_eq!(event.name, "mailboxes");
        let mut expected = [ids::compact(rig.mailbox.id), ids::compact(sales.id)];
        expected.sort_unstable();
        assert_eq!(texts_of(items_of(&event.mailboxes), "id"), expected);

        let anna = rig.user("anna").await.id;
        for mailbox in [rig.mailbox.id, sales.id] {
            let removed = rig.config.remove_mailbox_member(mailbox, anna).await;
            assert!(removed.expect("the member is removed"));
        }

        let is_empty = |event: &Event| items_of(&event.mailboxes).is_empty();
        while !is_empty(&stream.next().await.expect("the stream goes on")) {}
        rig.received(&letter("one", "first")).await;
        rig.look().await;
        let signs = [stream.text().await, stream.text().await];
        assert_eq!(signs, [Some(":\n\n".to_owned()), Some(":\n\n".to_owned())], "nothing of a lost mailbox is told");
    }

    async fn a_stream_ends_when_the_person_may_no_longer_read(store) {
        let rig = MailRig::new(store).await;
        let token = rig.token_of("anna").await;
        let (mut with_token, _) = token.follow().await;
        let (mut with_session, _) = rig.anna.follow().await;
        rig.clock.advance(HOUR / 2);
        assert!(with_token.has_ended().await, "the token has expired");
        token.get(EVENTS).await.is_problem(ErrorCode::Unauthorized);
        rig.anna.delete("/api/v1/session").await.has_no_content();
        assert!(with_session.has_ended().await, "the person signed out");

        let anna = rig.signed_in("anna").await;
        let (mut stream, _) = anna.follow().await;
        rig.suspend(&rig.acme).await;
        assert!(stream.has_ended().await, "the tenant is suspended");
    }

    async fn one_person_follows_in_a_limited_number_of_places(store) {
        let rig = MailRig::new(store).await;
        let carl = rig.member("carl", MailboxPermission::Read).await;
        let mut streams = Vec::new();
        for _ in 0..MAX_STREAMS {
            streams.push(rig.anna.follow().await.0);
        }

        let refused = rig.anna.get(EVENTS).await.is_problem(ErrorCode::RateLimited);
        assert_eq!(refused.header("Retry-After"), Some("30"));
        carl.follow().await;
        streams.pop();
        eventually("a closed stream makes room", async || {
            rig.anna.followed().await.status() == StatusCode::OK
        })
        .await;
    }

    async fn streams_end_when_the_server_stops_looking(store) {
        let rig = MailRig::new(store).await;
        let watch = Arc::clone(&rig.server.mail_watch);
        let looking = tokio::spawn(async move { watch.run().await });
        let (mut stream, _) = rig.anna.follow().await;
        rig.received(&letter("one", "first")).await;
        let event = stream.next().await.expect("the server looks by itself");
        assert_eq!(event.name, "changed");
        looking.abort();
        assert!(stream.has_ended().await);
    }
}
