use std::ops::RangeInclusive;

use super::problems::Problems;
use super::reader::SettingsReader;

pub const QUOTAS: RangeInclusive<i64> = 1024 * 1024..=1 << 50;
pub const DAILY_SEND_LIMITS: RangeInclusive<i64> = 0..=1_000_000;

#[derive(Debug, Clone)]
pub struct MailSettings {
    pub default_quota_bytes: i64,
    pub daily_send_limit: i64,
}

impl MailSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            default_quota_bytes: reader.value("Mail:DefaultQuotaBytes", 10 << 30),
            daily_send_limit: reader.value("Mail:DailySendLimit", 500),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems.add_unless(
            QUOTAS.contains(&self.default_quota_bytes),
            "Mail:DefaultQuotaBytes must be between 1048576 (1 MiB) and 1125899906842624 (1 PiB).",
        );
        problems.add_unless(
            DAILY_SEND_LIMITS.contains(&self.daily_send_limit),
            "Mail:DailySendLimit must be between 0 and 1000000.",
        );
    }
}
