use std::collections::HashMap;
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::Body;
use axum::response::Response;
use bytes::Bytes;
use eggmail_core::ids;
use http::request::Parts;
use http::{HeaderName, HeaderValue, header};
use hyper::body::Frame;
use serde::Serialize;
use tokio::sync::mpsc;
use tokio::time::{Instant, MissedTickBehavior, interval_at};
use uuid::Uuid;

use crate::api::Api;
use crate::api::answers::Answer;
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::{ApiError, ErrorCode};
use crate::mailboxes::mail_content::json_of;
use crate::mailboxes::watch::MailSubscription;

const MAX_STREAMS_OF_A_PERSON: usize = 20;
const EVENTS_IN_A_QUEUE: usize = 16;
pub const BETWEEN_CHECKS: Duration = Duration::from_secs(20);
const RETRY_WHEN_FULL: Duration = Duration::from_secs(30);
const RECONNECT_AFTER: &str = "retry: 5000\n";
const STILL_HERE: Bytes = Bytes::from_static(b":\n\n");
const EVENT_STREAM: HeaderValue = HeaderValue::from_static("text/event-stream");
const PROXY_BUFFERING: HeaderName = HeaderName::from_static("x-accel-buffering");

#[derive(Default)]
pub struct MailStreams(Mutex<HashMap<Uuid, usize>>);

pub struct OpenStream {
    streams: Arc<MailStreams>,
    user_id: Uuid,
}

impl MailStreams {
    pub fn open(self: &Arc<Self>, user_id: Uuid) -> Result<OpenStream, ApiError> {
        let mut counts = self.counts();
        let count = counts.entry(user_id).or_default();
        if *count >= MAX_STREAMS_OF_A_PERSON {
            let detail = "You follow your mail in too many places at once. Close some of them.";
            return Err(ApiError::rate_limited(detail, RETRY_WHEN_FULL));
        }

        *count += 1;
        Ok(OpenStream { streams: Arc::clone(self), user_id })
    }

    fn counts(&self) -> MutexGuard<'_, HashMap<Uuid, usize>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for OpenStream {
    fn drop(&mut self) {
        let mut counts = self.streams.counts();
        if let Some(count) = counts.get_mut(&self.user_id) {
            *count -= 1;
            if *count == 0 {
                counts.remove(&self.user_id);
            }
        }
    }
}

struct EventBody(mpsc::Receiver<Bytes>);

impl hyper::body::Body for EventBody {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        self.0.poll_recv(context).map(|event| event.map(|event| Ok(Frame::data(event))))
    }
}

#[derive(Serialize)]
struct MailboxesEvent {
    mailboxes: Vec<MailboxEvent>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MailboxEvent {
    id: String,
    change_sequence: i64,
}

fn event(name: &str, sequences: &[(Uuid, i64)]) -> String {
    let to_mailbox = |(id, change_sequence): &(Uuid, i64)| MailboxEvent {
        id: ids::compact(*id),
        change_sequence: *change_sequence,
    };
    let data = MailboxesEvent { mailboxes: sequences.iter().map(to_mailbox).collect() };
    format!("event: {name}\ndata: {}\n\n", json_of(&data))
}

struct Follower {
    api: Arc<Api>,
    parts: Parts,
    mailbox_ids: Vec<Uuid>,
    subscription: MailSubscription,
    _stream: OpenStream,
}

pub async fn follow(call: Call) -> Answer {
    let person = call.person().await?;
    let stream = call.api.mail_streams.open(person.user_id)?;
    let Call { api, parts, .. } = call;
    let mailbox_ids = mailboxes_of(&api, &person).await?;
    let subscription = api.mail_watch.subscribe(&mailbox_ids).await?;
    let (events, waiting) = mpsc::channel(EVENTS_IN_A_QUEUE);
    let follower = Follower { api, parts, mailbox_ids, subscription, _stream: stream };
    tokio::spawn(follower.run(events));
    let mut response = Response::new(Body::new(EventBody(waiting)));
    response.headers_mut().insert(header::CONTENT_TYPE, EVENT_STREAM);
    response.headers_mut().insert(PROXY_BUFFERING, HeaderValue::from_static("no"));
    Ok(response)
}

impl Follower {
    async fn run(mut self, events: mpsc::Sender<Bytes>) {
        let between_checks = self.api.time_between_mail_checks;
        let mut checks = interval_at(Instant::now() + between_checks, between_checks);
        checks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut next = Bytes::from(format!("{RECONNECT_AFTER}{}", self.mailboxes_event()));
        while events.send(next).await.is_ok() {
            next = tokio::select! {
                () = events.closed() => return,
                changed = self.subscription.changed() => match changed {
                    Some(changed) => event("changed", &changed).into(),
                    None => return,
                },
                _ = checks.tick() => match self.check().await {
                    Ok(next) => next,
                    Err(error) if is_passing(&error) => STILL_HERE,
                    Err(_) => return,
                },
            };
        }
    }

    async fn check(&mut self) -> Result<Bytes, ApiError> {
        let person = self.api.authenticator.person_still_there(&self.parts).await?;
        let mailbox_ids = mailboxes_of(&self.api, &person).await?;
        if mailbox_ids == self.mailbox_ids {
            return Ok(STILL_HERE);
        }

        self.subscription = self.api.mail_watch.subscribe(&mailbox_ids).await?;
        self.mailbox_ids = mailbox_ids;
        Ok(self.mailboxes_event().into())
    }

    fn mailboxes_event(&self) -> String {
        event("mailboxes", &self.subscription.sequences())
    }
}

pub fn is_passing(error: &ApiError) -> bool {
    matches!(error.code, ErrorCode::NotReady | ErrorCode::QueryTooSlow)
}

async fn mailboxes_of(api: &Api, person: &Person) -> Result<Vec<Uuid>, ApiError> {
    let memberships = api.storage.config.mailboxes_of_user(person.user_id).await?;
    let own = memberships.into_iter().map(|membership| membership.mailbox);
    let mut ids: Vec<_> = own.filter(|mailbox| mailbox.tenant_id == person.tenant.id).map(|mailbox| mailbox.id).collect();
    ids.sort_unstable();
    Ok(ids)
}
