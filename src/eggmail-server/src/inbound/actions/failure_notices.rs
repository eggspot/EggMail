use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use uuid::Uuid;

const TIME_BETWEEN_NOTICES: Duration = Duration::from_mins(1);
const MAX_ROUTES: usize = 10_000;

#[derive(Default)]
pub(super) struct FailureNotices {
    last: Mutex<HashMap<(Uuid, Option<Uuid>), Notice>>,
}

struct Notice {
    sent_at: Duration,
    left_out: u64,
}

impl FailureNotices {
    pub(super) fn left_out_before(&self, tenant_id: Uuid, route_id: Option<Uuid>, now: Duration) -> Option<u64> {
        let mut last = self.last.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (tenant_id, route_id);
        if let Some(notice) = last.get_mut(&key)
            && now.saturating_sub(notice.sent_at) < TIME_BETWEEN_NOTICES
        {
            notice.left_out += 1;
            return None;
        }

        if last.len() >= MAX_ROUTES {
            last.clear();
        }

        let previous = last.insert(key, Notice { sent_at: now, left_out: 0 });
        Some(previous.map_or(0, |notice| notice.left_out))
    }
}
