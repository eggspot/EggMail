use eggmail_mime::{HeaderList, Mailbox, MimeLimits};

use super::{DraftOriginal, DraftState, HEADER, OriginalAction};

fn state_in(message: &str) -> DraftState {
    DraftState::of(&HeaderList::parse(message.as_bytes()), &MimeLimits::default())
}

#[test]
fn unfinished_recipients_and_the_answered_message_survive_the_header() {
    let state = DraftState {
        to: vec!["Lan Anh <lan@exam".to_owned(), "bob@example.org".to_owned()],
        cc: vec!["x".repeat(500)],
        bcc: vec!["Nguyễn Văn Đức <duc@example.vn>".to_owned()],
        original: Some(DraftOriginal { id: "0123".to_owned(), action: OriginalAction::Forward }),
        agent_id: Some("4567".to_owned()),
    };
    let header = state.to_header();
    assert!(header.is_ascii() && header.split(' ').all(|word| (1..=64).contains(&word.len())), "{header}");
    let folded = header.replace(' ', "\r\n ");
    assert_eq!(state_in(&format!("To: someone@else.example\r\n{HEADER}: {folded}\r\n\r\n")), state);
}

#[test]
fn a_draft_of_a_mail_program_shows_the_recipients_of_its_headers() {
    let message = "To: \"Doe, \\\"Jo\\\" Jane\" <jane@example.org>, bob@example.org\r\nBcc: c@example.org\r\n\r\n";
    let state = state_in(message);
    assert_eq!(state.to, ["\"Doe, \\\"Jo\\\" Jane\" <jane@example.org>", "bob@example.org"]);
    assert_eq!((state.cc.len(), state.bcc.as_slice()), (0, &["c@example.org".to_owned()][..]));
    let first = Mailbox::parse(&state.to[0]).expect("a written recipient can be read again");
    assert_eq!((first.display_name(), first.addr_spec()), (Some("Doe, \"Jo\" Jane"), "jane@example.org"));
    for damaged in ["", "not base64!", "e30"] {
        let state = state_in(&format!("{HEADER}: {damaged}\r\nTo: bob@example.org\r\n\r\n"));
        assert_eq!(state.to, ["bob@example.org"], "{damaged:?}");
    }
}
