use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::LogLevel;
use eggmail_server::backup::ScheduledBackups;
use eggmail_server::settings::storage::BackupSettings;
use eggmail_testkit::accelerated;
use rusqlite::{Connection, OpenFlags};
use time::OffsetDateTime;
use time::macros::format_description;

use crate::stores::{DAY, HOUR, MINUTE, TestStore, lines_of};

const LOOK_ALIKES: [&str; 3] =
    ["precious", "eggmail-backup-not-a-timestamp", "eggmail-backup-20260101T000000000Z.keep"];
const FILE_NAMED_LIKE_A_BACKUP: &str = "eggmail-backup-20200101T000000000Z";

fn settings(copies_kept: usize) -> BackupSettings {
    BackupSettings { enabled: true, interval: DAY, copies_kept, directory: None }
}

fn folder(store: &TestStore) -> PathBuf {
    store.options.sqlite.data_directory.join("backups")
}

fn backups(store: &TestStore, settings: &BackupSettings) -> Option<Arc<ScheduledBackups>> {
    let storage = Arc::clone(&store.storage);
    ScheduledBackups::of_settings(settings, storage, store.clock.clone(), store.log.clone()).map(Arc::new)
}

fn keeping(store: &TestStore, copies_kept: usize) -> Arc<ScheduledBackups> {
    backups(store, &settings(copies_kept)).expect("backups are on")
}

async fn checked(backups: &Arc<ScheduledBackups>) -> Option<PathBuf> {
    backups.back_up_when_due().await.expect("the check works")
}

async fn made(backups: &Arc<ScheduledBackups>) -> PathBuf {
    checked(backups).await.expect("a backup was due")
}

fn name_at(at: OffsetDateTime) -> String {
    let stamp = format_description!("[year][month][day]T[hour][minute][second][subsecond digits:3]Z");
    format!("eggmail-backup-{}", at.format(stamp).expect("the time can be written"))
}

fn is_name_of_a_backup(name: &str) -> bool {
    let stamp = name.strip_prefix("eggmail-backup-").unwrap_or_default();
    let has_shape = |(index, sign): (usize, char)| match index {
        8 => sign == 'T',
        18 => sign == 'Z',
        _ => sign.is_ascii_digit(),
    };
    stamp.len() == 19 && stamp.chars().enumerate().all(has_shape)
}

fn copies_in(folder: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let directories = entries.map(|entry| entry.expect("readable")).filter(|entry| entry.path().is_dir());
    let names = directories.map(|entry| entry.file_name().into_string().expect("a plain name"));
    let mut names: Vec<_> = names.filter(|name| is_name_of_a_backup(name)).collect();
    names.sort();
    names
}

fn tenants_in(copy: &Path) -> i64 {
    let connection =
        Connection::open_with_flags(copy.join("config.db"), OpenFlags::SQLITE_OPEN_READ_ONLY).expect("the copy opens");
    let check: String =
        connection.query_row("PRAGMA integrity_check", [], |row| row.get(0)).expect("the copy is checked");
    assert_eq!(check, "ok");
    connection.query_row("SELECT count(*) FROM tenant", [], |row| row.get(0)).expect("the copy is readable")
}

on_sqlite_store! {
    async fn a_backup_is_a_consistent_copy_that_opens_and_holds_the_data(store) {
        store.add_tenant("Acme", store.now(), true).await;
        let backups = keeping(&store, 3);
        assert_eq!(backups.last_success(), None);
        let copy = made(&backups).await;
        assert_eq!(copy, folder(&store).join(name_at(store.now())));
        assert_eq!(tenants_in(&copy), 1);
        assert_eq!(backups.last_success(), Some(store.now()));
        let line = format!("Information backup: backup written to {}", copy.display());
        assert!(store.logged().contains(&line), "{:?}", store.logged());
    }

    async fn backups_follow_the_interval_and_only_the_newest_are_kept(store) {
        let backups = keeping(&store, 2);
        made(&backups).await;
        store.clock.advance(HOUR);
        assert_eq!(checked(&backups).await, None);
        for _ in 0..3 {
            store.clock.advance(25 * HOUR);
            made(&backups).await;
        }

        let kept = [name_at(store.now() - 25 * HOUR), name_at(store.now())];
        assert_eq!(copies_in(&folder(&store)), kept);
        assert_eq!(backups.last_success(), Some(store.now()));
    }

    async fn a_folder_of_its_own_is_used_when_one_is_set(store) {
        let elsewhere = store.directory().join("elsewhere").join("copies");
        let settings = BackupSettings { directory: Some(elsewhere.clone()), ..settings(1) };
        let copy = made(&backups(&store, &settings).expect("backups are on")).await;
        assert!(copy.starts_with(&elsewhere), "{}", copy.display());
        assert!(!folder(&store).exists());
    }

    async fn nothing_is_backed_up_when_backups_are_off(store) {
        let settings = BackupSettings { enabled: false, ..settings(1) };
        assert!(backups(&store, &settings).is_none());
    }

    async fn six_weeks_keep_exactly_the_newest_copies_each_made_when_the_interval_is_up(store) {
        let folder = folder(&store);
        for name in LOOK_ALIKES {
            fs::create_dir_all(folder.join(name)).expect("a folder can be made");
        }

        for name in [FILE_NAMED_LIKE_A_BACKUP, "notes.txt"] {
            fs::write(folder.join(name), "do not touch").expect("a file can be written");
        }

        let backups = keeping(&store, 3);
        let mut made = Vec::new();
        let checks = accelerated::scaled(6 * 7 * 4);
        for check in 0..checks {
            let day = check / 4;
            if check % 4 == 0 {
                store.add_tenant(&format!("Tenant {day}"), store.now(), true).await;
            }

            if let Some(copy) = checked(&backups).await {
                made.push(store.now());
                assert_eq!(copy, folder.join(name_at(store.now())));
                if made.len() % 5 == 0 {
                    assert_eq!(tenants_in(&copy), day as i64 + 1);
                }
            }

            let newest: Vec<_> = made.iter().rev().take(3).rev().copied().map(name_at).collect();
            assert_eq!(copies_in(&folder), newest);
            store.clock.advance(6 * HOUR);
        }

        assert_eq!(made.len(), checks / 4);
        assert!(made.windows(2).all(|pair| pair[1] - pair[0] == DAY), "{made:?}");
        assert_eq!(backups.last_success(), made.last().copied());
        for name in LOOK_ALIKES {
            assert!(folder.join(name).is_dir(), "{name}");
        }

        for name in [FILE_NAMED_LIKE_A_BACKUP, "notes.txt"] {
            assert!(folder.join(name).is_file(), "{name}");
        }
    }

    async fn a_restart_keeps_the_schedule_of_the_copies_on_disk(store) {
        made(&keeping(&store, 2)).await;
        let first_at = store.now();
        for restart in 1..=5 {
            store.clock.advance(4 * HOUR);
            let restarted = keeping(&store, 2);
            assert_eq!(restarted.last_success(), Some(first_at));
            assert_eq!(checked(&restarted).await, None, "restart {restart}");
        }

        store.clock.advance(4 * HOUR);
        made(&keeping(&store, 2)).await;
        assert_eq!(copies_in(&folder(&store)).len(), 2);
    }

    async fn failed_backups_keep_the_good_copies_and_are_tried_again_at_the_next_check(store) {
        let folder = folder(&store);
        let backups = keeping(&store, 2);
        made(&backups).await;
        store.clock.advance(DAY);
        made(&backups).await;
        let good = copies_in(&folder);
        for check in 1..=5 * 24 {
            store.clock.advance(HOUR);
            let in_the_way = folder.join(format!("{}.partial", name_at(store.now())));
            fs::write(&in_the_way, "a file where the copy would go").expect("a file can be written");
            let result = backups.back_up_when_due().await;
            assert_eq!(result.is_err(), check >= 24, "hour {check}: {result:?}");
            assert_eq!(copies_in(&folder), good);
        }

        store.clock.advance(MINUTE);
        let copy = made(&backups).await;
        assert_eq!(copies_in(&folder), [good[1].clone(), name_at(store.now())]);
        assert!(copy.join("config.db").is_file());
    }

    async fn a_copy_interrupted_half_way_is_not_counted_and_is_swept_by_the_next_check(store) {
        made(&keeping(&store, 2)).await;
        store.clock.advance(DAY);
        let folder = folder(&store);
        let interrupted = folder.join(format!("{}.partial", name_at(store.now() - MINUTE)));
        let foreign = folder.join("my-eggmail-backup-20260101T000000000Z.partial");
        for directory in [&interrupted, &foreign] {
            fs::create_dir(directory).expect("a folder can be made");
            fs::write(directory.join("config.db"), "half a file").expect("a file can be written");
        }

        let copy = made(&keeping(&store, 2)).await;
        assert!(!interrupted.exists());
        assert!(foreign.exists());
        assert_eq!(copies_in(&folder).len(), 2);
        assert!(copy.join("config.db").is_file());
        let line =
            format!("Information backup: removed the leftover of an interrupted backup: {}", interrupted.display());
        assert!(store.logged().contains(&line), "{:?}", store.logged());
    }

    async fn a_copy_dated_by_a_wrong_clock_does_not_stop_the_backups(store) {
        let folder = folder(&store);
        let from_the_future = folder.join(name_at(store.now() + 365 * DAY));
        fs::create_dir_all(&from_the_future).expect("a folder can be made");
        let backups = keeping(&store, 2);
        assert_eq!(backups.last_success(), None);
        for _ in 0..6 {
            made(&backups).await;
            store.clock.advance(DAY);
        }

        assert!(from_the_future.exists());
        assert_eq!(copies_in(&folder).len(), 3);
        assert_eq!(backups.last_success(), Some(store.now() - DAY));
        let mut warnings = store.log.at(LogLevel::Warning);
        warnings.retain(|warning| warning.source == "backup");
        assert_eq!(warnings.len(), 1, "{:?}", lines_of(&store.log));
        assert!(warnings[0].message.contains("is dated later than the clock"), "{}", warnings[0].message);
    }

    async fn a_copy_a_little_ahead_of_the_clock_still_counts(store) {
        let ahead = store.now() + Duration::from_secs(4 * 60);
        fs::create_dir_all(folder(&store).join(name_at(ahead))).expect("a folder can be made");
        let backups = keeping(&store, 2);
        assert_eq!(backups.last_success(), Some(ahead));
        assert_eq!(checked(&backups).await, None);
    }
}

on_postgres_store! {
    async fn postgres_has_its_own_backups(store) {
        assert!(backups(&store, &settings(3)).is_none());
    }
}
