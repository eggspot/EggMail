use super::*;

fn folder(name: &str, attribute: &str) -> SourceFolder {
    SourceFolder { id: format!("id of {name}"), name: name.to_owned(), attributes: vec![attribute.to_owned()] }
}

fn planned(folders: &[(&str, &str)]) -> Vec<(String, String)> {
    let folders: Vec<_> = folders.iter().map(|(name, attribute)| folder(name, attribute)).collect();
    plan(&folders).into_iter().map(|folder| (folder.name, folder.target.into())).collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected.iter().map(|(name, target)| ((*name).to_owned(), (*target).to_owned())).collect()
}

#[test]
fn a_gmail_account_is_copied_without_what_only_repeats_or_was_thrown_away() {
    let folders = [
        ("INBOX", ""),
        ("[Gmail]/Tất cả thư", "\\All"),
        ("[Gmail]/Thư rác", "\\Junk"),
        ("[Gmail]/Có gắn dấu sao", "\\Flagged"),
        ("[Gmail]/Quan trọng", "\\Important"),
        ("[Gmail]/Thùng rác", "\\Trash"),
        ("[Gmail]/Thư đã gửi", "\\Sent"),
        ("[Gmail]/Thư nháp", "\\Drafts"),
        ("Khách hàng/An Phát", ""),
        ("Hóa đơn", ""),
    ];
    let expected = [
        ("INBOX", "role:inbox"),
        ("[Gmail]/Thư đã gửi", "role:sent"),
        ("[Gmail]/Thư nháp", "role:drafts"),
        ("Hóa đơn", "folder:Hóa đơn"),
        ("Khách hàng/An Phát", "folder:Khách hàng/An Phát"),
        ("[Gmail]/Tất cả thư", "role:archive"),
    ];
    assert_eq!(planned(&folders), pairs(&expected));
}

#[test]
fn folders_without_attributes_are_known_by_their_name() {
    let folders = [
        ("INBOX", ""),
        ("INBOX/Sent", ""),
        ("INBOX/Work/2019", ""),
        ("INBOX/Trash", ""),
        ("INBOX/Trash/Work", ""),
        ("Trashy", ""),
        ("Archives", ""),
    ];
    let expected = [
        ("INBOX", "role:inbox"),
        ("INBOX/Sent", "role:sent"),
        ("INBOX/Work/2019", "folder:Work/2019"),
        ("Trashy", "folder:Trashy"),
        ("Archives", "role:archive"),
    ];
    assert_eq!(planned(&folders), pairs(&expected));
}

#[test]
fn a_name_this_server_does_not_take_is_mended() {
    let too_long = "x".repeat(300);
    for (name, expected) in [
        ("  Work /  2019 ", "Work/2019"),
        ("Work//2019/", "Work/2019"),
        ("Wo\u{7}rk", "Work"),
        ("/", "Imported"),
        ("", "Imported"),
        (too_long.as_str(), "Imported"),
    ] {
        assert_eq!(Target::of_name(name), Some(Target::Folder(expected.to_owned())), "{name}");
    }
}

#[test]
fn the_labels_of_gmail_choose_one_folder() {
    for (labels, expected) in [
        ("Inbox,Unread,Work", Some("role:inbox")),
        ("Sent,Opened", Some("role:sent")),
        ("Drafts,Inbox", Some("role:drafts")),
        ("Archived,Opened,\"Khách, hàng\"", Some("folder:Khách, hàng")),
        ("Opened,Important", Some("role:archive")),
        ("Spam,Unread", None),
        ("Trash,Work", None),
        ("Chat", None),
    ] {
        let target = Target::of_labels(&GmailLabels::parse(labels)).map(String::from);
        assert_eq!(target.as_deref(), expected, "{labels}");
    }
}

#[test]
fn a_target_is_read_back_as_it_was_saved() {
    for target in [Target::Role(MailFolderRole::Sent), Target::Folder("role:sent".to_owned())] {
        assert_eq!(Target::try_from(String::from(target.clone())), Ok(target));
    }

    for unknown in ["", "Work", "role:nothing"] {
        assert!(Target::try_from(unknown.to_owned()).is_err(), "{unknown}");
    }
}
