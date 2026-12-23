use super::GmailLabels;
use crate::folder_use::FolderUse;

#[test]
fn labels_tell_the_state_the_folder_and_the_persons_own_names() {
    let labels = GmailLabels::parse("Inbox,Important,Opened,Category Updates,Starred,\"Orders, 2025\",Suppliers/Lan");
    let expected = GmailLabels {
        is_starred: true,
        uses: vec![FolderUse::Inbox],
        own: vec!["Orders, 2025".to_owned(), "Suppliers/Lan".to_owned()],
        ..GmailLabels::default()
    };
    assert_eq!(labels, expected);
}

#[test]
fn a_vietnamese_account_is_understood() {
    let labels = GmailLabels::parse("Đã gửi, Chưa đọc, Danh mục Quảng cáo, Đơn hàng");
    assert!(labels.is_unread && labels.is_in(FolderUse::Sent), "{labels:?}");
    assert_eq!(labels.own, ["Đơn hàng"]);
}

#[test]
fn an_empty_list_says_nothing() {
    assert_eq!(GmailLabels::parse(" , "), GmailLabels::default());
}

#[test]
fn a_label_of_ones_own_named_archive_stays_a_label() {
    assert_eq!(GmailLabels::parse("Archive").own, ["Archive"]);
}
