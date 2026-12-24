use std::time::Duration;

use eggmail_core::Jitter;
use time::OffsetDateTime;

use crate::invalid_option::InvalidOption;
use crate::remote_reply::RemoteReply;
use crate::reply_classifier::DeliveryClass;
use crate::retry_after::hinted_delay;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3_600);

#[derive(Debug, Clone, PartialEq)]
pub struct RetryOptions {
    pub delays: Vec<Duration>,
    pub repeat_interval: Duration,
    pub jitter_share: f64,
    pub first_connection_retry_delay: Duration,
    pub greylist_min_delay: Duration,
    pub greylist_max_delay: Duration,
    pub throttle_multiplier: f64,
    pub throttle_min_delay: Duration,
    pub max_delay: Duration,
    pub min_hint: Duration,
    pub max_hint: Duration,
    pub final_attempt_margin: Duration,
}

impl Default for RetryOptions {
    fn default() -> Self {
        Self {
            delays: vec![2 * MINUTE, 5 * MINUTE, 15 * MINUTE, 30 * MINUTE, HOUR, 2 * HOUR, 4 * HOUR],
            repeat_interval: 4 * HOUR,
            jitter_share: 0.1,
            first_connection_retry_delay: MINUTE,
            greylist_min_delay: 5 * MINUTE,
            greylist_max_delay: 15 * MINUTE,
            throttle_multiplier: 2.0,
            throttle_min_delay: 10 * MINUTE,
            max_delay: 8 * HOUR,
            min_hint: Duration::from_secs(30),
            max_hint: 4 * HOUR,
            final_attempt_margin: MINUTE,
        }
    }
}

impl RetryOptions {
    fn validate(&self) -> Result<(), InvalidOption> {
        let fixed_delays = [
            self.repeat_interval,
            self.first_connection_retry_delay,
            self.greylist_min_delay,
            self.max_delay,
            self.min_hint,
        ];
        let mut all_delays = self.delays.iter().chain(&fixed_delays);
        InvalidOption::unless(!self.delays.is_empty(), "at least one retry delay is required")?;
        InvalidOption::unless(all_delays.all(|delay| !delay.is_zero()), "retry delays must be positive")?;
        InvalidOption::unless(
            self.greylist_max_delay >= self.greylist_min_delay,
            "the longest greylisting delay must not be shorter than the shortest one",
        )?;
        InvalidOption::unless(
            self.max_hint >= self.min_hint,
            "the longest accepted retry hint must not be shorter than the shortest one",
        )?;
        InvalidOption::unless((0.0..1.0).contains(&self.jitter_share), "the retry jitter must be in 0..1")?;
        InvalidOption::unless(self.throttle_multiplier >= 1.0, "the throttle multiplier must be at least 1")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetryDecision {
    At(OffsetDateTime),
    Expire,
}

#[derive(Debug, Clone)]
pub struct RetrySchedule {
    options: RetryOptions,
    jitter: Jitter,
}

impl RetrySchedule {
    pub fn new(options: RetryOptions, jitter: Jitter) -> Result<Self, InvalidOption> {
        options.validate()?;
        Ok(Self { options, jitter })
    }

    pub fn base_delay(&self, attempts_made: i64) -> Duration {
        let index = usize::try_from(attempts_made.max(1) - 1).unwrap_or(usize::MAX);
        self.options.delays.get(index).copied().unwrap_or(self.options.repeat_interval)
    }

    pub fn next_attempt(
        &self,
        attempts_made: i64,
        now: OffsetDateTime,
        expires_at: OffsetDateTime,
        class: DeliveryClass,
        reply: Option<&RemoteReply<'_>>,
    ) -> RetryDecision {
        let Some(remaining) = Duration::try_from(expires_at - now).ok().filter(|remaining| !remaining.is_zero()) else {
            return RetryDecision::Expire;
        };

        let delay = self.delay_after(attempts_made, class, reply);
        if delay < remaining {
            return RetryDecision::At(now + delay);
        }

        let margin = self.options.final_attempt_margin;
        if !margin.is_zero() && remaining >= 2 * margin {
            return RetryDecision::At(expires_at - margin);
        }

        RetryDecision::Expire
    }

    fn delay_after(&self, attempts_made: i64, class: DeliveryClass, reply: Option<&RemoteReply<'_>>) -> Duration {
        let options = &self.options;
        let base = self.base_delay(attempts_made);
        let within_greylist_window =
            |delay: Duration| delay.clamp(options.greylist_min_delay, options.greylist_max_delay);
        let planned = match class {
            DeliveryClass::TransientGreylist => within_greylist_window(base),
            DeliveryClass::TransientThrottle => {
                let longest = options.max_delay.as_secs_f64();
                let multiplied = (base.as_secs_f64() * options.throttle_multiplier).min(longest);
                Duration::from_secs_f64(multiplied).max(options.throttle_min_delay)
            }
            _ if attempts_made <= 1 && is_connection_problem(reply) => base.min(options.first_connection_retry_delay),
            _ => base,
        };
        let spread = self.jitter.spread(planned.min(options.max_delay), options.jitter_share);
        let delay = if class == DeliveryClass::TransientGreylist { within_greylist_window(spread) } else { spread };
        let hint = reply.and_then(|reply| hinted_delay(reply.text));
        hint.map_or(delay, |hint| hint.clamp(options.min_hint, options.max_hint).max(delay))
    }
}

fn is_connection_problem(reply: Option<&RemoteReply<'_>>) -> bool {
    reply.is_none_or(|reply| {
        reply.code == 421 || reply.enhanced_status().is_some_and(|status| status.class == 4 && status.subject == 4)
    })
}
