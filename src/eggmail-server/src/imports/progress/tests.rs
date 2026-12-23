use eggmail_storage::records::MailFolderRole;
use time::macros::datetime;

use super::*;

fn inbox() -> FolderProgress {
    FolderProgress::new("INBOX", "INBOX", Target::Role(MailFolderRole::Inbox))
}

fn work() -> FolderProgress {
    FolderProgress::new("Work", "Work", Target::Folder("Work".to_owned()))
}

#[test]
fn progress_is_read_back_as_it_was_saved() {
    let progress = ImportProgress {
        server: Some(ServerAddress {
            host: "imap.example.com".to_owned(),
            port: 993,
            starts_unencrypted: false,
            user_name: "lan@example.com".to_owned(),
        }),
        folders: vec![FolderProgress { uid_validity: 7, last_uid: 12, copied: 3, ..inbox() }, work()],
        not_copied: NotCopied { left_out: 1, too_large: 2, unreadable: 3 },
        upload: Some(UploadProgress {
            file: "all.mbox".to_owned(),
            folder: Some("Old".to_owned()),
            size: 1 << 33,
            next_offset: 1 << 32,
            is_mbox: true,
            is_inside_large_message: true,
        }),
        problem: Some("unreachable".to_owned()),
        try_again_at: Some(1_700_000_000),
        failures: 4,
        broken_downloads: 2,
    };
    assert_eq!(ImportProgress::parse(&progress.to_json()), progress);
    for unknown in ["", "{}", "[]", "{\"folders\":5}"] {
        assert_eq!(ImportProgress::parse(unknown), ImportProgress::default(), "{unknown}");
    }
}

#[test]
fn the_totals_are_those_of_all_folders() {
    let mut progress = ImportProgress { folders: vec![inbox(), work()], ..ImportProgress::default() };
    for (folder, (copied, skipped, remaining)) in progress.folders.iter_mut().zip([(3, 1, 6), (0, 2, 0)]) {
        (folder.copied, folder.skipped) = (copied, skipped);
        folder.count_remaining(remaining);
    }

    let record = progress.to_record();
    assert_eq!((record.total_messages, record.copied_messages, record.skipped_messages), (12, 3, 3));
}

#[test]
fn a_new_list_of_folders_continues_the_known_ones() {
    let known = FolderProgress { last_uid: 9, copied: 9, is_done: true, ..inbox() };
    let mut progress = ImportProgress { folders: vec![known.clone(), work()], ..ImportProgress::default() };
    let added = FolderProgress::new("New", "New", Target::Folder("New".to_owned()));
    progress.follow(vec![added.clone(), inbox()]);
    assert_eq!(progress.folders, [added, known]);
}

#[test]
fn running_again_looks_into_every_folder_once_more() {
    let known = FolderProgress { last_uid: 9, copied: 9, is_done: true, ..inbox() };
    let mut progress = ImportProgress { folders: vec![known.clone()], ..ImportProgress::default() };
    progress.not_copied.too_large = 1;
    progress.fails_with(ImportProblem::Unreachable, Some(datetime!(2026-10-12 12:30 UTC)));
    assert_eq!((progress.failures, progress.problem.as_deref()), (1, Some("unreachable")));
    assert_eq!(progress.try_again_at, Some(datetime!(2026-10-12 12:30 UTC).unix_timestamp()));

    progress.starts_again();
    let expected =
        ImportProgress { folders: vec![FolderProgress { is_done: false, ..known }], ..ImportProgress::default() };
    assert_eq!(progress, expected);
}

#[test]
fn files_share_the_counts_of_a_folder() {
    let mut progress = ImportProgress::default();
    let (old, inbox) = (Target::Folder("Old".to_owned()), Target::Role(MailFolderRole::Inbox));
    for target in [&old, &inbox, &old] {
        progress.folder_of(target).copied += 1;
    }

    let counts: Vec<_> = progress.folders.iter().map(|folder| (folder.name.as_str(), folder.copied)).collect();
    assert_eq!(counts, [("Old", 2), ("inbox", 1)]);
}
