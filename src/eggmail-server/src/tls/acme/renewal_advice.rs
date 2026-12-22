use eggmail_core::jitter::Jitter;
use instant_acme::RenewalInfo;
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};
use url::Url;

use super::authority::RenewalSuggestion;
use super::error::AcmeError;

const DEFAULT_CHECK_INTERVAL: Duration = Duration::hours(6);
const SHORTEST_CHECK_INTERVAL: Duration = Duration::minutes(1);
const LONGEST_CHECK_INTERVAL: Duration = Duration::days(1);
const LASTING_ERROR_CHECK_INTERVAL: Duration = Duration::hours(6);
const FIRST_TEMPORARY_ERROR_CHECK_INTERVAL: Duration = Duration::minutes(5);
const SAFETY_REMAINING_SHARE: f64 = 1.0 / 6.0;
const SAME_WINDOW_TOLERANCE: Duration = Duration::minutes(5);
const SHORTEST_AGE: Duration = Duration::days(1);
const SHORTEST_AGE_SHARE: i32 = 20;
const MAX_COUNTED_FAILURES: u32 = 30;
const MAX_DOUBLINGS: u32 = 10;
const MAX_EXPLANATION_URL_LENGTH: usize = 2048;
const MAX_ERROR_LENGTH: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenewalWindow {
    #[serde(with = "time::serde::rfc3339")]
    pub start: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub end: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub renew_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenewalAdvice {
    pub thumbprint: String,
    pub window: Option<RenewalWindow>,
    #[serde(with = "time::serde::rfc3339")]
    pub checked_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub next_check_at: OffsetDateTime,
    pub explanation_url: Option<String>,
    pub error: Option<String>,
    pub failures: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct RenewalRules {
    pub renew_at_remaining_share: f64,
    pub check_interval: std::time::Duration,
}

impl RenewalAdvice {
    pub fn parse(json: Option<&str>, thumbprint: &str) -> Option<Self> {
        let advice: Self = serde_json::from_str(json?).ok()?;
        advice.thumbprint.eq_ignore_ascii_case(thumbprint).then_some(advice)
    }

    pub fn of_suggestion(
        thumbprint: &str,
        suggestion: &RenewalSuggestion,
        previous: Option<&Self>,
        now: OffsetDateTime,
        jitter: &Jitter,
    ) -> Self {
        let RenewalInfo { suggested_window, explanation_url } = &suggestion.info;
        let (start, end) = (suggested_window.start, suggested_window.end);
        if end <= start {
            let error = AcmeError::new("the CA's suggested window ends before it starts");
            return Self::after_failure(thumbprint, previous, now, &error);
        }

        let planned = previous.and_then(|previous| previous.window).filter(|window| window.is_same_as(start, end));
        let renew_at = planned.map_or_else(
            || start + jitter.up_to((end - start).unsigned_abs()),
            |window| window.renew_at,
        );
        let wait = suggestion.ask_again_after.map_or(DEFAULT_CHECK_INTERVAL, in_bounds);
        Self {
            window: Some(RenewalWindow { start, end, renew_at }),
            explanation_url: explanation_url.as_deref().and_then(safe_link),
            ..Self::empty(thumbprint, now, wait)
        }
    }

    pub fn after_failure(
        thumbprint: &str,
        previous: Option<&Self>,
        now: OffsetDateTime,
        error: &AcmeError,
    ) -> Self {
        let failures = previous.map_or(0, |previous| previous.failures).saturating_add(1).min(MAX_COUNTED_FAILURES);
        let usual = if error.is_temporary() {
            let doubled = FIRST_TEMPORARY_ERROR_CHECK_INTERVAL * (1 << (failures - 1).min(MAX_DOUBLINGS));
            doubled.min(LASTING_ERROR_CHECK_INTERVAL)
        } else {
            LASTING_ERROR_CHECK_INTERVAL
        };
        let asked = error.retry_after.map(in_bounds).unwrap_or_default();
        Self {
            window: previous.and_then(|previous| previous.window),
            explanation_url: previous.and_then(|previous| previous.explanation_url.clone()),
            error: Some(error.message.chars().take(MAX_ERROR_LENGTH).collect()),
            failures,
            ..Self::empty(thumbprint, now, usual.max(asked))
        }
    }

    pub fn without_renewal_info(thumbprint: &str, now: OffsetDateTime) -> Self {
        Self::empty(thumbprint, now, LONGEST_CHECK_INTERVAL)
    }

    fn empty(thumbprint: &str, now: OffsetDateTime, wait: Duration) -> Self {
        Self {
            thumbprint: thumbprint.to_owned(),
            window: None,
            checked_at: now,
            next_check_at: now + wait,
            explanation_url: None,
            error: None,
            failures: 0,
        }
    }

    pub fn is_outdated(&self, now: OffsetDateTime) -> bool {
        self.next_check_at <= now || self.next_check_at > now + LONGEST_CHECK_INTERVAL
    }
}

impl RenewalWindow {
    fn is_same_as(&self, start: OffsetDateTime, end: OffsetDateTime) -> bool {
        (self.start - start).abs() <= SAME_WINDOW_TOLERANCE
            && (self.end - end).abs() <= SAME_WINDOW_TOLERANCE
            && (start..=end).contains(&self.renew_at)
    }
}

impl RenewalRules {
    pub fn is_due(
        &self,
        window: Option<&RenewalWindow>,
        not_before: OffsetDateTime,
        not_after: OffsetDateTime,
        now: OffsetDateTime,
    ) -> bool {
        let (lifetime, remaining) = (not_after - not_before, not_after - now);
        if remaining <= lifetime * SAFETY_REMAINING_SHARE.min(self.renew_at_remaining_share) {
            return true;
        }

        match window {
            Some(window) => {
                let is_old_enough = now - not_before >= SHORTEST_AGE.max(lifetime / SHORTEST_AGE_SHARE);
                is_old_enough && window.renew_at <= now + self.check_interval
            }
            None => remaining <= lifetime * self.renew_at_remaining_share,
        }
    }
}

fn in_bounds(wait: std::time::Duration) -> Duration {
    let wait = Duration::try_from(wait).unwrap_or(LONGEST_CHECK_INTERVAL);
    wait.clamp(SHORTEST_CHECK_INTERVAL, LONGEST_CHECK_INTERVAL)
}

fn safe_link(text: &str) -> Option<String> {
    let url = Url::parse(text).ok().filter(|url| url.scheme() == "https")?;
    Some(String::from(url)).filter(|url| url.len() <= MAX_EXPLANATION_URL_LENGTH)
}
