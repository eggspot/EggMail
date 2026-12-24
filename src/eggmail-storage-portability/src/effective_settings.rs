use std::collections::BTreeMap;
use std::time::Duration;

use eggmail_storage::StorageOptions;

pub const HISTORY_MODE: &str = "History:Mode";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub key: &'static str,
    pub from: String,
    pub to: String,
}

pub fn describe(options: &StorageOptions) -> BTreeMap<&'static str, String> {
    let StorageOptions { history, retention, content, queue, inbound, mail, .. } = options;
    let content_mode = if content.retain { "Retain" } else { "None" };
    BTreeMap::from([
        (HISTORY_MODE, history.mode.name().to_owned()),
        ("History:RecentEvents", history.recent_events.to_string()),
        ("Retention:MetadataDays", retention.metadata_days.to_string()),
        ("Content:Mode", content_mode.to_owned()),
        ("Content:RetentionDays", content.retention_days.to_string()),
        ("Content:StoreAttachments", content.store_attachments.to_string()),
        ("Content:AllowAttachmentStorage", content.allow_attachment_storage.to_string()),
        ("Content:MaxStoredBodyBytes", content.max_stored_body_bytes.to_string()),
        ("Content:StoreSubject", content.store_subject.to_string()),
        ("Queue:MaxLifetime", time_span(queue.max_lifetime)),
        ("Stats:HourlyRetentionDays", retention.stats_hourly_days.to_string()),
        ("Stats:DailyRetentionDays", retention.stats_daily_days.to_string()),
        ("Retention:UsageDays", retention.usage_days.to_string()),
        ("Stats:RecipientDomainTopNHourly", retention.recipient_domain_top_n_hourly.to_string()),
        ("Stats:RecipientDomainTopNDaily", retention.recipient_domain_top_n_daily.to_string()),
        ("Stats:MaxSeriesPerHour", retention.max_series_per_hour.to_string()),
        ("Webhooks:OutboxRetentionDays", retention.webhook_outbox_days.to_string()),
        ("Webhooks:AttemptLogDays", retention.webhook_attempt_log_days.to_string()),
        ("Inbound:RetentionDays", inbound.retention_days.to_string()),
        ("Inbound:MaxRetentionDays", inbound.max_retention_days.to_string()),
        ("Mail:DiscardedDays", mail.discarded_days.to_string()),
        ("Mail:RemovalDays", mail.removal_days.to_string()),
        ("Mail:ActivityDays", mail.activity_days.to_string()),
        ("Mail:ObjectDeleteDelayDays", mail.object_delete_delay_days.to_string()),
    ])
}

pub fn differences(from: &StorageOptions, to: &StorageOptions) -> Vec<Difference> {
    let pairs = describe(from).into_iter().zip(describe(to).into_values());
    pairs.filter(|((_, from), to)| from != to).map(|((key, from), to)| Difference { key, from, to }).collect()
}

fn time_span(duration: Duration) -> String {
    let seconds = duration.as_secs();
    let (days, hours, minutes) = (seconds / 86_400, seconds / 3600 % 24, seconds / 60 % 60);
    let days = if days > 0 { format!("{days}.") } else { String::new() };
    let fraction = match duration.subsec_nanos() / 100 {
        0 => String::new(),
        ticks => format!(".{ticks:07}"),
    };
    format!("{days}{hours:02}:{minutes:02}:{:02}{fraction}", seconds % 60)
}
