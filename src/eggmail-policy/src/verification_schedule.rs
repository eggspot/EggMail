use std::time::Duration;

use eggmail_storage::records::{Domain, DomainStatus};
use time::OffsetDateTime;

use crate::invalid_option::InvalidOption;

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3_600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordsCheck {
    AllCorrect,
    NotCorrect,
    DnsTemporaryFailure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationOptions {
    pub initial_interval: Duration,
    pub initial_phase: Duration,
    pub medium_interval: Duration,
    pub medium_phase: Duration,
    pub slow_interval: Duration,
    pub verified_interval: Duration,
    pub confirm_failure_interval: Duration,
    pub temporary_failure_interval: Duration,
    pub failed_interval: Duration,
    pub dns_retry_interval: Duration,
    pub failures_until_temporary_failure: i64,
    pub temporary_failure_grace: Duration,
    pub verify_now_min_interval: Duration,
}

impl Default for VerificationOptions {
    fn default() -> Self {
        Self {
            initial_interval: Duration::from_secs(90),
            initial_phase: 15 * MINUTE,
            medium_interval: 15 * MINUTE,
            medium_phase: 24 * HOUR,
            slow_interval: HOUR,
            verified_interval: 24 * HOUR,
            confirm_failure_interval: 15 * MINUTE,
            temporary_failure_interval: HOUR,
            failed_interval: 24 * HOUR,
            dns_retry_interval: 5 * MINUTE,
            failures_until_temporary_failure: 2,
            temporary_failure_grace: 72 * HOUR,
            verify_now_min_interval: Duration::from_secs(30),
        }
    }
}

impl VerificationOptions {
    fn validate(&self) -> Result<(), InvalidOption> {
        let intervals = [
            self.initial_interval,
            self.initial_phase,
            self.medium_interval,
            self.medium_phase,
            self.slow_interval,
            self.verified_interval,
            self.confirm_failure_interval,
            self.temporary_failure_interval,
            self.failed_interval,
            self.dns_retry_interval,
            self.temporary_failure_grace,
        ];
        InvalidOption::unless(
            intervals.iter().all(|interval| !interval.is_zero()),
            "the domain verification intervals must be positive",
        )?;
        InvalidOption::unless(
            self.failures_until_temporary_failure >= 1,
            "a domain needs at least one failed check to count as failing",
        )
    }
}

#[derive(Debug, Clone)]
pub struct VerificationSchedule {
    options: VerificationOptions,
}

struct Transition {
    status: DomainStatus,
    consecutive_failures: i64,
    temporary_failure_since: Option<OffsetDateTime>,
    sending_paused: bool,
    next_check_in: Duration,
}

impl VerificationSchedule {
    pub fn new(options: VerificationOptions) -> Result<Self, InvalidOption> {
        options.validate()?;
        Ok(Self { options })
    }

    pub fn first_check_at(&self, created_at: OffsetDateTime) -> OffsetDateTime {
        created_at + self.options.initial_interval
    }

    pub fn after_check(
        &self,
        domain: &Domain,
        check: RecordsCheck,
        now: OffsetDateTime,
        error: Option<&str>,
    ) -> Domain {
        let next = self.transition(domain, check, now);
        let last_error = match check {
            RecordsCheck::AllCorrect => None,
            RecordsCheck::NotCorrect | RecordsCheck::DnsTemporaryFailure => {
                error.map(str::to_owned).or_else(|| domain.last_error.clone())
            }
        };
        Domain {
            status: next.status,
            consecutive_failures: next.consecutive_failures,
            temporary_failure_since: next.temporary_failure_since,
            sending_paused: next.sending_paused,
            last_checked_at: Some(now),
            next_check_at: Some(now + next.next_check_in),
            last_error,
            ..domain.clone()
        }
    }

    pub fn unverified_interval(&self, created_at: OffsetDateTime, now: OffsetDateTime) -> Duration {
        let options = &self.options;
        let age = now - created_at;
        if age < options.initial_phase {
            options.initial_interval
        } else if age < options.initial_phase + options.medium_phase {
            options.medium_interval
        } else {
            options.slow_interval
        }
    }

    pub fn wait_before_verify_now(&self, last_checked_at: Option<OffsetDateTime>, now: OffsetDateTime) -> Duration {
        let elapsed = last_checked_at.and_then(|last| Duration::try_from(now - last).ok());
        elapsed.map_or(Duration::ZERO, |elapsed| self.options.verify_now_min_interval.saturating_sub(elapsed))
    }

    fn transition(&self, domain: &Domain, check: RecordsCheck, now: OffsetDateTime) -> Transition {
        let options = &self.options;
        let unchanged = Transition {
            status: domain.status,
            consecutive_failures: domain.consecutive_failures,
            temporary_failure_since: domain.temporary_failure_since,
            sending_paused: domain.sending_paused,
            next_check_in: options.dns_retry_interval,
        };
        match check {
            RecordsCheck::DnsTemporaryFailure if domain.status == DomainStatus::Pending => {
                return Transition { status: DomainStatus::Verifying, ..unchanged };
            }
            RecordsCheck::DnsTemporaryFailure => return unchanged,
            RecordsCheck::AllCorrect => {
                return Transition {
                    status: DomainStatus::Verified,
                    consecutive_failures: 0,
                    temporary_failure_since: None,
                    sending_paused: domain.sending_paused && domain.status != DomainStatus::Failed,
                    next_check_in: options.verified_interval,
                };
            }
            RecordsCheck::NotCorrect => {}
        }

        let failures = domain.consecutive_failures + 1;
        let failing = Transition { consecutive_failures: failures, ..unchanged };
        match domain.status {
            DomainStatus::Pending | DomainStatus::Verifying => Transition {
                status: DomainStatus::Verifying,
                temporary_failure_since: None,
                next_check_in: self.unverified_interval(domain.created_at, now),
                ..failing
            },
            DomainStatus::Verified if failures >= options.failures_until_temporary_failure => Transition {
                status: DomainStatus::TemporaryFailure,
                temporary_failure_since: Some(now),
                next_check_in: options.temporary_failure_interval,
                ..failing
            },
            DomainStatus::Verified => Transition {
                temporary_failure_since: None,
                next_check_in: options.confirm_failure_interval,
                ..failing
            },
            DomainStatus::TemporaryFailure => {
                let since = domain.temporary_failure_since.unwrap_or(now);
                let grace_is_over = now - since >= options.temporary_failure_grace;
                Transition {
                    status: if grace_is_over { DomainStatus::Failed } else { DomainStatus::TemporaryFailure },
                    temporary_failure_since: Some(since),
                    sending_paused: grace_is_over || domain.sending_paused,
                    next_check_in: if grace_is_over {
                        options.failed_interval
                    } else {
                        options.temporary_failure_interval
                    },
                    ..failing
                }
            }
            DomainStatus::Failed => {
                Transition { sending_paused: true, next_check_in: options.failed_interval, ..failing }
            }
        }
    }
}
