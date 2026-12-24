use eggmail_imap_server::{FlagSet, SystemFlags, UidSelection};
use eggmail_storage::records::{MailFlags, MailUids};

use super::{flags_of, number, sequence, stored_flags, stored_sequence, stored_uids};

#[test]
fn flags_survive_the_way_there_and_back() {
    let everything = MailFlags::SEEN
        | MailFlags::FLAGGED
        | MailFlags::ANSWERED
        | MailFlags::FORWARDED
        | MailFlags::DRAFT
        | MailFlags::DELETED;
    for (flags, keywords, system, shown) in [
        (MailFlags::NONE, "", SystemFlags::NONE, vec![]),
        (MailFlags::SEEN, "work", SystemFlags::SEEN, vec!["work"]),
        (MailFlags::FORWARDED, "", SystemFlags::NONE, vec!["$Forwarded"]),
        (everything, "$label1 later", SystemFlags::ALL, vec!["$Forwarded", "$label1", "later"]),
    ] {
        let shown_flags = flags_of(flags, keywords);
        let expected = FlagSet { system, keywords: shown.into_iter().map(str::to_owned).collect() };
        assert_eq!(shown_flags, expected);
        let (stored, stored_keywords) = stored_flags(shown_flags.system, &shown_flags.keywords);
        assert_eq!((stored, stored_keywords.join(" ").as_str()), (flags, keywords));
    }
}

#[test]
fn a_forwarded_mark_is_known_in_any_case() {
    let (flags, keywords) = stored_flags(SystemFlags::NONE, &["$FORWARDED".to_owned(), "Work".to_owned()]);
    assert_eq!((flags, keywords), (MailFlags::FORWARDED, vec!["work".to_owned()]));
}

#[test]
fn numbers_stay_in_their_range() {
    assert_eq!([number(-1), number(7), number(i64::MAX)], [0, 7, u32::MAX]);
    assert_eq!([sequence(-1), sequence(7)], [0, 7]);
    assert_eq!([stored_sequence(7), stored_sequence(u64::MAX)], [7, i64::MAX]);
    assert_eq!(stored_uids(&UidSelection::ALL), MailUids::Range(1..=i64::from(u32::MAX)));
    assert_eq!(stored_uids(&UidSelection::Listed(vec![3, 9])), MailUids::Listed(vec![3, 9]));
}
