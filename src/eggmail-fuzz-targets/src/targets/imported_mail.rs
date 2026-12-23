use eggmail_import::mbox::{is_mbox, split, unquoted};
use eggmail_import::{GmailLabels, SavedMail};
use eggmail_mime::inspection::{contains_bare_cr, contains_bare_lf};

pub(crate) fn run(input: &[u8]) {
    let _ = is_mbox(input);
    for is_inside_large_message in [false, true] {
        let beginning = split(input, false, is_inside_large_message);
        assert!(beginning.read <= input.len(), "more was read than there is");
        let whole = split(input, true, is_inside_large_message);
        assert_eq!(whole.read, input.len(), "the last part is read to its end");
        assert!(whole.messages.starts_with(&beginning.messages), "the messages of a part change with what follows");
        for message in whole.messages {
            read(&unquoted(message), message.len());
        }
    }

    read(input, input.len());
    let _ = GmailLabels::parse(&String::from_utf8_lossy(input));
}

fn read(message: &[u8], quoted_length: usize) {
    assert!(message.len() <= quoted_length, "unquoting only removes characters");
    let saved = SavedMail::read(message);
    assert!(!contains_bare_lf(&saved.raw) && !contains_bare_cr(&saved.raw), "a bare line ending is left");
    assert!(saved.raw.len() <= message.len() * 2, "reading more than doubled the size");
}
