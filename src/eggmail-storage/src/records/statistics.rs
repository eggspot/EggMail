use time::OffsetDateTime;
use uuid::Uuid;

use super::stored_enum;

stored_enum!(StatCounter {
    Accepted = 0 => "accepted",
    Delivered = 1 => "delivered",
    Deferred = 2 => "deferred",
    HardBounce = 3 => "hard_bounce",
    SoftBounce = 4 => "soft_bounce",
    Expired = 5 => "expired",
    Complained = 6 => "complained",
    Rejected = 7 => "rejected",
    Suppressed = 8 => "suppressed",
});

pub const STAT_COUNTERS: usize = 9;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StatKey {
    pub hour_start: OffsetDateTime,
    pub tenant_id: Uuid,
    pub sending_domain: String,
    pub recipient_domain: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatCounts([i64; STAT_COUNTERS]);

impl StatCounts {
    pub fn new(counts: [i64; STAT_COUNTERS]) -> Self {
        Self(counts)
    }

    pub fn of(counter: StatCounter, count: i64) -> Self {
        let mut counts = Self::default();
        counts.0[counter as usize] = count;
        counts
    }

    pub fn get(&self, counter: StatCounter) -> i64 {
        self.0[counter as usize]
    }

    pub fn add(&mut self, other: &Self) {
        for (total, count) in self.0.iter_mut().zip(other.0) {
            *total += count;
        }
    }

    pub fn total(&self) -> i64 {
        self.0.iter().sum()
    }

    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|count| *count == 0)
    }

    pub fn as_array(&self) -> &[i64; STAT_COUNTERS] {
        &self.0
    }
}

stored_enum!(StatPeriod {
    Hour = 0 => "hour",
    Day = 1 => "day",
});

#[derive(Debug, Clone, PartialEq)]
pub struct StatRow {
    pub period_start: OffsetDateTime,
    pub period: StatPeriod,
    pub tenant_id: Uuid,
    pub sending_domain: String,
    pub recipient_domain: String,
    pub counts: StatCounts,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecentEvent {
    pub at: OffsetDateTime,
    pub tenant_id: Uuid,
    pub event_type: String,
    pub recipient_domain: String,
    pub detail: Option<String>,
}
