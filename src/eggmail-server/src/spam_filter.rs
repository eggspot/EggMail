use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::metrics::{Counter, Histogram, Instrument};
use eggmail_http_client::{HeaderMap, HeaderName, HeaderValue, HttpClient, HttpRequest, Method, Reach, Url};
use serde::Deserialize;
use tokio::time::timeout;

use crate::error::{Result, ServerError};
use crate::settings::spam_filter::SpamFilterSettings;

const LOG_SOURCE: &str = "spam filter";
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
const CLIENT_ADDRESS: HeaderName = HeaderName::from_static("ip");
const HELO: HeaderName = HeaderName::from_static("helo");
const SENDER: HeaderName = HeaderName::from_static("from");
const RECIPIENT: HeaderName = HeaderName::from_static("rcpt");
const HOST_NAME: HeaderName = HeaderName::from_static("hostname");
const PASSWORD: HeaderName = HeaderName::from_static("password");

pub static CHECKS: Counter = Counter::labeled(
    "mta.spam.checks",
    "{message}",
    "Messages to mailboxes the spam filter looked at by result (clean, spam, refused, try_later, unavailable)",
    &["result"],
);
pub static CHECK_DURATION: Histogram =
    Histogram::of_seconds("mta.spam.check.duration", "Time the spam filter took to judge one message", &[]);
pub static LESSONS: Counter = Counter::labeled(
    "mta.spam.lessons",
    "{message}",
    "Messages taught to the spam filter by kind (spam, ham) and result (learned, failed)",
    &["kind", "result"],
);

pub static INSTRUMENTS: [Instrument; 3] =
    [Instrument::Counter(&CHECKS), Instrument::Histogram(&CHECK_DURATION), Instrument::Counter(&LESSONS)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpamAction {
    Deliver,
    PutIntoSpam,
    Refuse,
    TryLater,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpamVerdict {
    pub action: SpamAction,
    pub score: f64,
    pub required_score: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct ScannedMail<'a> {
    pub client: IpAddr,
    pub helo: &'a str,
    pub sender: &'a str,
    pub recipients: &'a [&'a str],
    pub message: &'a Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lesson {
    Spam,
    Ham,
}

#[derive(Deserialize)]
struct Answer {
    action: String,
    #[serde(default)]
    score: f64,
    #[serde(default)]
    required_score: f64,
}

pub struct SpamFilter {
    http: HttpClient,
    check_url: Url,
    learn_url: Option<Url>,
    password: Option<HeaderValue>,
    host_name: String,
    timeout: Duration,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
}

impl SpamFilter {
    pub fn of_settings(
        settings: &SpamFilterSettings,
        host_name: &str,
        http: HttpClient,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Result<Option<Self>> {
        let Some(check_url) = settings.check_url() else {
            return Ok(None);
        };
        let password = settings.password.load().map_err(ServerError::new)?;
        let password = password.map(|password| HeaderValue::from_str(&password)).transpose();
        let mut password = password
            .map_err(|_| ServerError::new("The password of SpamFilter:Rspamd must be printable ASCII characters."))?;
        if let Some(password) = &mut password {
            password.set_sensitive(true);
        }

        Ok(Some(Self {
            http,
            check_url,
            learn_url: settings.learn_url(),
            password,
            host_name: host_name.to_owned(),
            timeout: settings.timeout,
            clock,
            log,
        }))
    }

    pub async fn check(&self, mail: ScannedMail<'_>) -> Option<SpamVerdict> {
        let started = self.clock.monotonic();
        let answer = self.ask(mail).await;
        CHECK_DURATION.record(self.clock.elapsed_since(started).as_secs_f64());
        match answer {
            Ok(verdict) => {
                CHECKS.add_for(&[result_of(verdict.action)], 1);
                Some(verdict)
            }
            Err(error) => {
                CHECKS.add_for(&["unavailable"], 1);
                let message = "the spam filter gave no verdict; the message is delivered without one";
                self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                None
            }
        }
    }

    pub fn learns(&self) -> bool {
        self.learn_url.is_some()
    }

    pub async fn learn(&self, lesson: Lesson, message: Bytes) {
        let Some(learn_url) = &self.learn_url else {
            return;
        };
        let (kind, path) = match lesson {
            Lesson::Spam => ("spam", "learnspam"),
            Lesson::Ham => ("ham", "learnham"),
        };
        let result = match self.call(&below(learn_url, path), HeaderMap::new(), message).await {
            Ok(_) => "learned",
            Err(error) => {
                let message = "a message could not be taught to the spam filter";
                self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                "failed"
            }
        };
        LESSONS.add_for(&[kind, result], 1);
    }

    async fn ask(&self, mail: ScannedMail<'_>) -> Result<SpamVerdict> {
        let mut headers = HeaderMap::new();
        let mut add = |name: HeaderName, value: &str| {
            if let Ok(value) = HeaderValue::from_bytes(value.as_bytes()) {
                headers.append(name, value);
            }
        };
        add(CLIENT_ADDRESS, &mail.client.to_string());
        add(HELO, mail.helo);
        add(SENDER, mail.sender);
        add(HOST_NAME, &self.host_name);
        for recipient in mail.recipients {
            add(RECIPIENT, recipient);
        }

        let answer = self.call(&self.check_url, headers, mail.message.clone()).await?;
        let answer: Answer = serde_json::from_slice(&answer)
            .map_err(|error| ServerError::new("the spam filter answered no verdict").caused_by(error))?;
        Ok(SpamVerdict {
            action: action_of(&answer.action),
            score: answer.score,
            required_score: answer.required_score,
        })
    }

    async fn call(&self, url: &Url, mut headers: HeaderMap, message: Bytes) -> Result<Vec<u8>> {
        headers.extend(self.password.clone().map(|password| (PASSWORD, password)));
        let request = HttpRequest { method: Method::POST, url, headers, body: message, reach: Reach::Anywhere };
        let answered = async {
            let response = self.http.send(request).await.map_err(ServerError::of)?;
            let status = response.status;
            let content = response.body.read(MAX_ANSWER_BYTES).await.map_err(ServerError::of)?;
            if status.is_success() {
                Ok(content.bytes)
            } else {
                Err(ServerError::new(format!("the spam filter answered {status}")))
            }
        };
        let in_time = timeout(self.timeout, answered).await;
        in_time.unwrap_or_else(|_| Err(ServerError::new("the spam filter did not answer in time")))
    }
}

pub fn below(base: &Url, path: &str) -> Url {
    let mut url = base.clone();
    url.set_path(&format!("{}/{path}", base.path().trim_end_matches('/')));
    url
}

fn action_of(action: &str) -> SpamAction {
    match action {
        "reject" => SpamAction::Refuse,
        "soft reject" => SpamAction::TryLater,
        "add header" | "rewrite subject" | "quarantine" => SpamAction::PutIntoSpam,
        _ => SpamAction::Deliver,
    }
}

fn result_of(action: SpamAction) -> &'static str {
    match action {
        SpamAction::Deliver => "clean",
        SpamAction::PutIntoSpam => "spam",
        SpamAction::Refuse => "refused",
        SpamAction::TryLater => "try_later",
    }
}
