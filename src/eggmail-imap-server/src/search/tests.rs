use eggmail_mime::structure::MessageEnvelope;
use eggmail_mime::{AddressEntry, HeaderList, MessageAddresses, MessageStructure};
use time::macros::datetime;
use uuid::Uuid;

use super::{Candidate, FoundUids};
use crate::command::{Criterion, DateField, DateRelation, NumberSet, Numbering};
use crate::flags::{FlagSet, SystemFlags};
use crate::service::{MessageDetails, MessageState};

const HEADER: &[u8] = b"X-Topic: =?utf-8?B?UGjhu58=?= soup\r\nList-Id: <news.example.org>\r\n\r\n";

fn message() -> MessageDetails {
    let anna = AddressEntry { name: Some("Anna Ngô".to_owned()), address: "anna@example.org".to_owned() };
    MessageDetails {
        state: MessageState {
            uid: 7,
            id: Uuid::nil(),
            mod_sequence: 50,
            flags: FlagSet { system: SystemFlags::SEEN, keywords: vec!["$label1".to_owned()] },
        },
        received_at: datetime!(2026-12-05 03:04:05 UTC),
        sent_at: Some(datetime!(2026-12-04 23:59:00 UTC)),
        size: 1000,
        envelope: MessageEnvelope {
            subject: Some("Phở on Friday".to_owned()),
            message_id: Some("<1@example.org>".to_owned()),
            addresses: MessageAddresses { from: vec![anna], ..MessageAddresses::default() },
            ..MessageEnvelope::default()
        },
        structure: MessageStructure::default(),
    }
}

fn header(name: &str, text: &str) -> Criterion {
    Criterion::Header { name: name.to_owned(), text: text.to_owned() }
}

fn date(field: DateField, relation: DateRelation, day: u8) -> Criterion {
    let date = datetime!(2026-12-01 00:00 UTC).date().replace_day(day).expect("a day of December");
    Criterion::Date { field, relation, date }
}

fn not(criterion: Criterion) -> Criterion {
    Criterion::Not(Box::new(criterion))
}

#[test]
fn criteria_look_at_everything_known_about_a_message() {
    let words = Criterion::Words("soup".to_owned());
    let set = Criterion::Messages {
        set: NumberSet::parse("1:3").expect("a set of numbers"),
        numbering: Numbering::Sequence,
    };
    let found = FoundUids {
        by_words: vec![("soup".to_owned(), vec![2, 7])],
        by_set: vec![(set.clone(), vec![5, 7])],
    };
    let cases = [
        (Criterion::Everything, true),
        (Criterion::Flag(SystemFlags::SEEN), true),
        (not(Criterion::Flag(SystemFlags::SEEN)), false),
        (Criterion::Keyword("$Label1".to_owned()), true),
        (Criterion::Keyword("$Label2".to_owned()), false),
        (words, true),
        (Criterion::Words("salad".to_owned()), false),
        (set, true),
        (Criterion::ModifiedSince(50), true),
        (Criterion::ModifiedSince(51), false),
        (Criterion::LargerThan(1000), false),
        (Criterion::SmallerThan(1001), true),
        (header("subject", "PHỞ"), true),
        (header("From", "ngô"), true),
        (header("From", "ANNA@"), true),
        (header("To", ""), false),
        (header("Message-ID", "<1@example.org>"), true),
        (header("X-Topic", "phở soup"), true),
        (header("List-ID", ""), true),
        (header("X-Other", ""), false),
        (date(DateField::Received, DateRelation::On, 5), true),
        (date(DateField::Received, DateRelation::Before, 5), false),
        (date(DateField::Sent, DateRelation::Before, 5), true),
        (date(DateField::Sent, DateRelation::Since, 4), true),
        (date(DateField::Sent, DateRelation::Since, 5), false),
    ];
    let message = message();
    let headers = HeaderList::parse(HEADER);
    let candidate = Candidate { state: &message.state, details: Some(&message), headers: Some(&headers) };
    for (criterion, expected) in cases {
        assert_eq!(criterion.matches(candidate, &found), Some(expected), "{criterion:?}");
    }
}

#[test]
fn more_is_loaded_only_when_the_answer_depends_on_it() {
    let message = message();
    let seen = || Criterion::Flag(SystemFlags::SEEN);
    let large = || Criterion::LargerThan(5);
    let topic = || header("X-Topic", "soup");
    let either = |first, second| Criterion::Either(Box::new(first), Box::new(second));
    let cases = [
        (Criterion::All(vec![not(seen()), large()]), false, Some(false)),
        (Criterion::All(vec![large(), not(seen())]), false, Some(false)),
        (Criterion::All(vec![seen(), large()]), false, None),
        (either(large(), seen()), false, Some(true)),
        (either(large(), not(seen())), false, None),
        (not(large()), false, None),
        (topic(), false, None),
        (topic(), true, None),
        (Criterion::All(vec![large(), not(large()), topic()]), true, Some(false)),
    ];
    for (criterion, has_details, expected) in cases {
        let details = has_details.then_some(&message);
        let candidate = Candidate { state: &message.state, details, headers: None };
        assert_eq!(criterion.matches(candidate, &FoundUids::default()), expected, "{criterion:?}");
    }
}
