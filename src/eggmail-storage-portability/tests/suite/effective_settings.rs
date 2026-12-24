use std::time::Duration;

use eggmail_storage::StorageOptions;
use eggmail_storage::options::HistoryMode;
use eggmail_storage_portability::effective_settings::{Difference, HISTORY_MODE, describe, differences};

#[test]
fn the_defaults_that_shape_behavior_are_named() {
    let settings = describe(&StorageOptions::default());
    for (key, value) in [
        (HISTORY_MODE, "Full"),
        ("Retention:MetadataDays", "30"),
        ("Retention:UsageDays", "400"),
        ("Content:RetentionDays", "7"),
        ("Queue:MaxLifetime", "5.00:00:00"),
    ] {
        assert_eq!(settings[key], value, "{key}");
    }
}

#[test]
fn only_what_differs_is_reported() {
    let from = StorageOptions::default();
    assert!(differences(&from, &from).is_empty());
    let mut to = from.clone();
    to.history.mode = HistoryMode::StatsOnly;
    to.retention.metadata_days = 14;
    to.queue.max_lifetime = Duration::from_millis(5_400_500);
    let difference = |key, from: &str, to: &str| Difference { key, from: from.to_owned(), to: to.to_owned() };
    let expected = [
        difference(HISTORY_MODE, "Full", "StatsOnly"),
        difference("Queue:MaxLifetime", "5.00:00:00", "01:30:00.5000000"),
        difference("Retention:MetadataDays", "30", "14"),
    ];
    assert_eq!(differences(&from, &to), expected);
}
