use std::sync::Arc;
use std::thread;
use std::time::Duration;

use eggmail_storage::records::{Domain, DomainStatus};
use eggmail_testkit::ManualClock;
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

pub(crate) const NOW: OffsetDateTime = datetime!(2026-10-12 08:30 UTC);
pub(crate) const TENANT: Uuid = Uuid::from_u128(0xa);
pub(crate) const OTHER_TENANT: Uuid = Uuid::from_u128(0xb);
pub(crate) const SECOND: Duration = Duration::from_secs(1);
pub(crate) const MINUTE: Duration = Duration::from_secs(60);
pub(crate) const HOUR: Duration = Duration::from_secs(3_600);
pub(crate) const DAY: Duration = Duration::from_secs(86_400);

pub(crate) fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::starting_at(NOW))
}

pub(crate) fn domain(name: &str, status: DomainStatus) -> Domain {
    Domain {
        id: Uuid::new_v4(),
        tenant_id: TENANT,
        name: name.to_owned(),
        status,
        return_path_host: None,
        return_path_verified: false,
        created_at: NOW - 40 * DAY,
        last_checked_at: Some(NOW),
        next_check_at: Some(NOW),
        consecutive_failures: 0,
        temporary_failure_since: None,
        sending_paused: false,
        last_error: None,
    }
}

pub(crate) fn on_threads(count: usize, work: impl Fn(usize) + Sync) {
    thread::scope(|scope| {
        for worker in 0..count {
            let work = &work;
            scope.spawn(move || work(worker));
        }
    });
}
