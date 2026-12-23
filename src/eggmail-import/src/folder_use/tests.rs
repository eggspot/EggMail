use super::FolderUse;

#[test]
fn the_attributes_of_a_folder_tell_its_use() {
    let cases: [(&[&str], Option<FolderUse>); 5] = [
        (&["\\HasNoChildren", "\\Sent"], Some(FolderUse::Sent)),
        (&["\\junk"], Some(FolderUse::Spam)),
        (&["\\All", "\\HasNoChildren"], Some(FolderUse::EveryMessage)),
        (&["\\Flagged"], Some(FolderUse::Selection)),
        (&["\\HasChildren"], None),
    ];
    for (attributes, expected) in cases {
        assert_eq!(FolderUse::of_attributes(attributes), expected, "{attributes:?}");
    }
}

#[test]
fn a_usual_name_tells_the_use_too() {
    let cases = [
        ("Sent Items", Some(FolderUse::Sent)),
        ("Đã gửi", Some(FolderUse::Sent)),
        (" THÙNG RÁC ", Some(FolderUse::Trash)),
        ("INBOX", Some(FolderUse::Inbox)),
        ("Junk E-mail", Some(FolderUse::Spam)),
        ("Archive 2019", None),
        ("Work", None),
    ];
    for (name, expected) in cases {
        assert_eq!(FolderUse::of_name(name), expected, "{name}");
    }
}
