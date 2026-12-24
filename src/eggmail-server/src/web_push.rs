pub mod encryption;
pub mod keys;

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_http_client::{HttpClient, HttpRequest, Reach};
use eggmail_storage::Storage;
use eggmail_storage::records::{MailFolderRole, MailMessage, PushSubscription};
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use serde::Serialize;
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio::time::timeout;
use url::Url;
use uuid::Uuid;

use self::encryption::encrypt;
use self::keys::PushKeys;
use crate::error::{Result, ServerError};
use crate::mailboxes::metrics;
use crate::mailboxes::person_preferences::{Notifies, PersonPreferences};

const LOG_SOURCE: &str = "web push";
const MOST_WAITING: usize = 1000;
const AT_ONCE: usize = 16;
const TIME_FOR_ONE: Duration = Duration::from_secs(10);
const KEPT_BY_THE_PUSH_SERVICE: HeaderValue = HeaderValue::from_static("86400");
const MAX_ANSWER_BYTES: usize = 4096;
const LONGEST_NAME: usize = 100;
const LONGEST_SUBJECT: usize = 200;
const TTL: HeaderName = HeaderName::from_static("ttl");

struct Arrival {
    mailbox_id: Uuid,
    mailbox_address: String,
    message: Announced,
}

struct Announced {
    id: Uuid,
    thread_id: Uuid,
    folder_id: Uuid,
    from: String,
    subject: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Notification<'n> {
    mailbox_id: String,
    mailbox: &'n str,
    message_id: String,
    thread_id: String,
    folder_id: String,
    from: &'n str,
    subject: &'n str,
}

pub struct WebPushServices {
    pub storage: Arc<Storage>,
    pub keys: PushKeys,
    pub http: HttpClient,
    pub reach: Reach,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
}

pub struct WebPush {
    services: WebPushServices,
    arrivals: mpsc::Sender<Arrival>,
    waiting: Mutex<mpsc::Receiver<Arrival>>,
}

impl WebPush {
    pub fn new(services: WebPushServices) -> Self {
        let (arrivals, waiting) = mpsc::channel(MOST_WAITING);
        Self { services, arrivals, waiting: Mutex::new(waiting) }
    }

    pub fn public_key(&self) -> String {
        URL_SAFE_NO_PAD.encode(self.services.keys.public_key())
    }

    pub fn announce(&self, mailbox_id: Uuid, mailbox_address: &str, message: &MailMessage) {
        let cut = |text: &str, longest| text.chars().take(longest).collect::<String>();
        let from = message.from_name.as_deref().or(message.from_address.as_deref()).unwrap_or_default();
        let message = Announced {
            id: message.id,
            thread_id: message.thread_id,
            folder_id: message.folder_id,
            from: cut(from, LONGEST_NAME),
            subject: cut(message.subject.as_deref().unwrap_or_default(), LONGEST_SUBJECT),
        };
        let arrival = Arrival { mailbox_id, mailbox_address: mailbox_address.to_owned(), message };
        if self.arrivals.try_send(arrival).is_err() {
            metrics::PUSHED.add_for(&["dropped"], 1);
        }
    }

    pub async fn run(self: Arc<Self>) {
        let mut waiting = self.waiting.lock().await;
        let places = Arc::new(Semaphore::new(AT_ONCE));
        while let Some(arrival) = waiting.recv().await {
            let Ok(place) = Arc::clone(&places).acquire_owned().await else {
                return;
            };
            let push = Arc::clone(&self);
            tokio::spawn(async move {
                if let Err(error) = push.tell(&arrival).await {
                    let message = "the browsers of a mailbox could not be told about new mail";
                    push.services.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                }

                drop(place);
            });
        }
    }

    async fn tell(&self, arrival: &Arrival) -> Result<()> {
        let Storage { config, mail, .. } = &*self.services.storage;
        let mut subscriptions = Vec::new();
        for member in config.mailbox_members(arrival.mailbox_id).await? {
            let own = config.push_subscriptions(member.user_id).await?;
            if own.is_empty() {
                continue;
            }

            let is_there = config.dashboard_user(member.user_id).await?.is_some_and(|user| user.enabled);
            let preferences = PersonPreferences::of(config.user_preference(member.user_id).await?.as_ref());
            if is_there && preferences.notifies == Notifies::Inbox {
                subscriptions.extend(own);
            }
        }

        if subscriptions.is_empty() {
            return Ok(());
        }

        let folders = mail.folders(arrival.mailbox_id).await?;
        let is_inbox = folders
            .iter()
            .any(|folder| folder.id == arrival.message.folder_id && folder.role == MailFolderRole::Inbox);
        if !is_inbox {
            return Ok(());
        }

        let message = &arrival.message;
        let notification = Notification {
            mailbox_id: ids::compact(arrival.mailbox_id),
            mailbox: &arrival.mailbox_address,
            message_id: ids::compact(message.id),
            thread_id: ids::compact(message.thread_id),
            folder_id: ids::compact(message.folder_id),
            from: &message.from,
            subject: &message.subject,
        };
        let content = serde_json::to_vec(&notification).map_err(ServerError::of)?;
        for subscription in subscriptions {
            let sent = timeout(TIME_FOR_ONE, self.send(&subscription, &content)).await;
            let outcome = match sent {
                Ok(Ok(outcome)) => outcome,
                Ok(Err(error)) => {
                    let message = "a push service could not be reached";
                    self.services.log.write(LogLevel::Debug, LOG_SOURCE, message, Some(&error));
                    "failed"
                }
                Err(_) => "failed",
            };
            metrics::PUSHED.add_for(&[outcome], 1);
        }

        Ok(())
    }

    async fn send(&self, subscription: &PushSubscription, content: &[u8]) -> Result<&'static str> {
        let url = Url::parse(&subscription.endpoint).map_err(ServerError::of)?;
        let body = encrypt(content, &subscription.client_key, &subscription.auth_secret).map_err(ServerError::of)?;
        let authorization = self.services.keys.authorization_for(&url, self.services.clock.now())?;
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, HeaderValue::try_from(authorization).map_err(ServerError::of)?);
        headers.insert(header::CONTENT_ENCODING, HeaderValue::from_static("aes128gcm"));
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
        headers.insert(TTL, KEPT_BY_THE_PUSH_SERVICE);
        let request = HttpRequest {
            method: Method::POST,
            url: &url,
            headers,
            body: Bytes::from(body),
            reach: self.services.reach.clone(),
        };
        let response = self.services.http.send(request).await.map_err(ServerError::of)?;
        let status = response.status;
        let _ = response.body.read(MAX_ANSWER_BYTES).await;
        if matches!(status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            self.services.storage.config.delete_push_subscription(subscription.id).await?;
            return Ok("gone");
        }

        Ok(if status.is_success() { "sent" } else { "refused" })
    }
}
