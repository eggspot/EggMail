use time::macros::datetime;

use super::{MailState, SavedMail};
use crate::folder_use::FolderUse;

const SEEN: MailState = MailState {
    is_seen: true,
    is_flagged: false,
    is_answered: false,
    is_forwarded: false,
    is_draft: false,
    is_deleted: false,
};

fn mail_with(headers: &str) -> SavedMail {
    SavedMail::read(format!("{headers}Subject: a\n\ntext\n").as_bytes())
}

#[test]
fn the_notes_of_a_program_tell_the_state_and_leave_the_message() {
    let cases = [
        ("", SEEN),
        ("Status: RO\n", SEEN),
        ("Status: O\n", MailState::default()),
        ("Status: RO\nX-Status: AF\n", MailState { is_answered: true, is_flagged: true, ..SEEN }),
        ("X-Status: T\n", MailState { is_draft: true, ..MailState::default() }),
        ("X-Mozilla-Status: 1007\n", MailState { is_flagged: true, is_answered: true, is_forwarded: true, ..SEEN }),
        ("X-Mozilla-Status: 0009\nX-Mozilla-Status2: 00000000\n", MailState { is_deleted: true, ..SEEN }),
        ("X-Mozilla-Status: 0000\nX-Mozilla-Keys:   \n", MailState::default()),
        (
            "X-GM-THRID: 1650\nX-Gmail-Labels: Inbox,Unread,Starred\n",
            MailState { is_flagged: true, ..MailState::default() },
        ),
    ];
    for (headers, expected) in cases {
        let mail = mail_with(headers);
        assert_eq!(mail.state, expected, "{headers:?}");
        assert_eq!(mail.raw, b"Subject: a\r\n\r\ntext\r\n", "{headers:?}");
    }
}

#[test]
fn labels_are_read_when_they_are_encoded_and_folded() {
    let mail = mail_with("X-Gmail-Labels: =?UTF-8?Q?=C4=90=C6=A1n_h=C3=A0ng?=,\n Sent\n");
    let labels = mail.labels.expect("labels");
    assert_eq!((labels.own, labels.uses), (vec!["Đơn hàng".to_owned()], vec![FolderUse::Sent]));
}

#[test]
fn the_newest_trace_line_tells_when_a_message_arrived() {
    let received = "Received: by a; Tue, 5 Mar 2019 12:34:56 +0700\nReceived: by b; Tue, 5 Mar 2019 01:00:00 +0000\n";
    let sent = "Date: Mon, 4 Mar 2019 10:00:00 +0000\n";
    let cases = [
        (format!("{received}{sent}"), Some(datetime!(2019-03-05 05:34:56 UTC))),
        (format!("Received: by a\n{sent}"), Some(datetime!(2019-03-04 10:00 UTC))),
        (sent.to_owned(), Some(datetime!(2019-03-04 10:00 UTC))),
        ("Date: soon\n".to_owned(), None),
    ];
    for (headers, expected) in cases {
        assert_eq!(mail_with(&headers).received_at, expected, "{headers:?}");
    }
}

#[test]
fn a_header_named_status_with_other_words_is_no_state() {
    assert_eq!(mail_with("Status: Shipped\n").state, SEEN);
}

#[test]
fn hostile_content_is_read_without_a_panic() {
    for content in [&b""[..], b"\n", b"X-Gmail-Labels: \"", b"\xff\xfe\n\n", b"Status:", b"X-Mozilla-Status: zz\n\n"] {
        SavedMail::read(content);
    }
}
