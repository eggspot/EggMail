use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::stores::config::ConfigStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::sync::{Mutex as AsyncMutex, watch};

use super::LOG_SOURCE;
use super::error::AcmeError;
use crate::error::Result;

pub const REFRESH_INTERVAL: Duration = Duration::from_millis(50);

const TOKEN_LIFETIME: Duration = Duration::from_hours(2);
const BETWEEN_WARNINGS: Duration = Duration::from_mins(1);
const TOKEN_LENGTHS: std::ops::RangeInclusive<usize> = 16..=256;
const STATE_KEY: &str = "http01";

#[derive(Debug, Clone, PartialEq, Eq)]
enum ListenerState {
    Starting,
    Listening,
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChallengeAnswer {
    token: String,
    key_authorization: String,
    expires_at: i64,
}

#[derive(Default)]
struct SharedAnswers {
    answers: HashMap<String, ChallengeAnswer>,
    read_at: Option<Duration>,
    warned_at: Option<Duration>,
}

pub struct HttpChallenges {
    config: ConfigStore,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    own: Mutex<HashMap<String, ChallengeAnswer>>,
    shared: AsyncMutex<SharedAnswers>,
    writing: AsyncMutex<()>,
    listener: watch::Sender<ListenerState>,
}

impl HttpChallenges {
    pub fn new(config: ConfigStore, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self {
            config,
            clock,
            log,
            own: Mutex::default(),
            shared: AsyncMutex::default(),
            writing: AsyncMutex::default(),
            listener: watch::Sender::new(ListenerState::Starting),
        }
    }

    pub(super) fn listener_started(&self) {
        self.listener.send_replace(ListenerState::Listening);
    }

    pub(super) fn listener_failed(&self, problem: &str) {
        self.listener.send_replace(ListenerState::Unavailable(problem.to_owned()));
    }

    pub async fn wait_for_listener(&self, longest: Duration) -> Result<(), AcmeError> {
        let mut listener = self.listener.subscribe();
        let decided = listener.wait_for(|state| *state != ListenerState::Starting);
        let state = match tokio::time::timeout(longest, decided).await {
            Ok(Ok(state)) => state.clone(),
            _ => ListenerState::Starting,
        };
        match state {
            ListenerState::Listening => Ok(()),
            ListenerState::Unavailable(problem) => Err(AcmeError::listener_unavailable(problem)),
            ListenerState::Starting => {
                Err(AcmeError::listener_unavailable("The HTTP-01 listener has not started."))
            }
        }
    }

    pub async fn publish(
        &self,
        certificate_name: &str,
        token: &str,
        key_authorization: &str,
    ) -> Result<(), AcmeError> {
        if !is_plausible_token(token) {
            return Err(AcmeError::new("The CA sent an HTTP-01 token that is not valid base64url text."));
        }

        let answer = ChallengeAnswer {
            token: token.to_owned(),
            key_authorization: key_authorization.to_owned(),
            expires_at: (self.clock.now() + TOKEN_LIFETIME).unix_timestamp(),
        };
        self.own().insert(token.to_owned(), answer.clone());
        self.change_stored(certificate_name, |answers| {
            answers.retain(|known| known.token != token);
            answers.push(answer);
        })
        .await?;
        tokio::time::sleep(REFRESH_INTERVAL * 2).await;
        Ok(())
    }

    pub async fn remove(&self, certificate_name: &str, token: &str) -> Result<(), AcmeError> {
        self.own().remove(token);
        self.change_stored(certificate_name, |answers| answers.retain(|known| known.token != token)).await?;
        Ok(())
    }

    pub async fn find(&self, token: &str) -> Option<String> {
        if !is_plausible_token(token) {
            return None;
        }

        let now = self.clock.now();
        let own = self.own().get(token).filter(|answer| is_current(answer, now)).cloned();
        if let Some(answer) = own {
            return Some(answer.key_authorization);
        }

        let mut shared = self.shared.lock().await;
        self.refresh(&mut shared, now).await;
        let answer = shared.answers.get(token).filter(|answer| is_current(answer, now))?;
        Some(answer.key_authorization.clone())
    }

    async fn change_stored(
        &self,
        certificate_name: &str,
        change: impl FnOnce(&mut Vec<ChallengeAnswer>),
    ) -> Result<()> {
        let _writing = self.writing.lock().await;
        let renewals = self.config.acme_renewals().await?;
        let stored = renewals.into_iter().find(|renewal| renewal.certificate_name == certificate_name);
        let state = stored.and_then(|renewal| renewal.challenge_state_json);
        let mut answers = answers_in(state.as_deref(), self.clock.now());
        change(&mut answers);
        let state = (!answers.is_empty()).then(|| json!({ STATE_KEY: answers }).to_string());
        self.config.set_acme_challenge_state(certificate_name, state.as_deref()).await?;
        Ok(())
    }

    async fn refresh(&self, shared: &mut SharedAnswers, now: OffsetDateTime) {
        let tick = self.clock.monotonic();
        let is_older = |since: Option<Duration>, age: Duration| since.is_none_or(|since| tick - since >= age);
        if !is_older(shared.read_at, REFRESH_INTERVAL) {
            return;
        }

        shared.read_at = Some(tick);
        match self.config.acme_renewals().await {
            Ok(renewals) => {
                let states = renewals.iter().flat_map(|one| answers_in(one.challenge_state_json.as_deref(), now));
                shared.answers = states.map(|answer| (answer.token.clone(), answer)).collect();
            }
            Err(error) if is_older(shared.warned_at, BETWEEN_WARNINGS) => {
                shared.warned_at = Some(tick);
                let message = "the HTTP-01 challenge tokens could not be read from the store; logged once a minute";
                self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
            }
            Err(_) => {}
        }
    }

    fn own(&self) -> MutexGuard<'_, HashMap<String, ChallengeAnswer>> {
        self.own.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn is_plausible_token(token: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    TOKEN_LENGTHS.contains(&token.len()) && token.bytes().all(is_allowed)
}

fn is_current(answer: &ChallengeAnswer, now: OffsetDateTime) -> bool {
    answer.expires_at > now.unix_timestamp()
}

fn answers_in(state: Option<&str>, now: OffsetDateTime) -> Vec<ChallengeAnswer> {
    let mut state: Value = state.and_then(|state| serde_json::from_str(state).ok()).unwrap_or_default();
    let entries = state.get_mut(STATE_KEY).and_then(Value::as_array_mut).map(std::mem::take).unwrap_or_default();
    entries
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .filter(|answer: &ChallengeAnswer| is_current(answer, now) && is_plausible_token(&answer.token))
        .collect()
}
