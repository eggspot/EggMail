use eggmail_storage::records::MailLabel;
use uuid::Uuid;

use super::keyword_for;

fn label(id: u128, name: &str, keyword: &str) -> MailLabel {
    MailLabel {
        mailbox_id: Uuid::nil(),
        id: Uuid::from_u128(id),
        name: name.to_owned(),
        color: "gray".to_owned(),
        keyword: keyword.to_owned(),
    }
}

#[test]
fn the_keyword_of_a_label_can_be_read_in_other_mail_programs() {
    let cases = [
        ("Invoices", "label-invoices"),
        ("To do: today!", "label-to-do-today"),
        ("2027", "label-2027"),
        ("Hóa đơn", "label-00000000000000000000000000000001"),
        ("!!!", "label-00000000000000000000000000000001"),
    ];
    for (name, keyword) in cases {
        assert_eq!(keyword_for(&label(1, name, ""), &[]), keyword, "{name}");
    }
}

#[test]
fn two_labels_never_share_a_keyword() {
    let first = label(1, "To do", "label-to-do");

    assert_eq!(keyword_for(&label(2, "to-do", ""), &[first]), "label-00000000000000000000000000000002");
}
