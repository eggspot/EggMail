use bytes::Bytes;
use eggmail_mime::date;

use super::parse;
use crate::command::{
    Command, ContentItem, Copying, Criterion, DateField, DateRelation, FetchItem, Fetching, KnownState, Listing,
    NumberSet, Numbering, Partial, SectionText, Selecting, StatusItem, StoreMode, Storing,
};
use crate::flags::{FlagSet, SystemFlags};

fn command(line: &str) -> Command {
    let request = parse(Bytes::from(format!("a1 {line}\r\n"))).unwrap_or_else(|error| panic!("{line}: {error:?}"));
    assert_eq!(request.tag, "a1");
    request.command
}

fn refusal(line: &str) -> &'static str {
    let error = parse(Bytes::from(format!("a1 {line}\r\n"))).expect_err(line);
    assert_eq!(error.tag.as_deref(), Some("a1"), "{line}");
    error.reason
}

fn set(text: &str) -> NumberSet {
    NumberSet::parse(text).expect("a set of numbers")
}

fn not(criterion: Criterion) -> Criterion {
    Criterion::Not(Box::new(criterion))
}

fn fetching(line: &str) -> Fetching {
    match command(line) {
        Command::Fetch(fetching) => fetching,
        other => panic!("not a FETCH: {other:?}"),
    }
}

fn content_of(item: &str) -> ContentItem {
    match fetching(&format!("FETCH 1 {item}")).items.as_slice() {
        [FetchItem::Content(content)] => content.clone(),
        other => panic!("not one part: {other:?}"),
    }
}

fn criterion(keys: &str) -> Criterion {
    match command(&format!("SEARCH {keys}")) {
        Command::Search { numbering: Numbering::Sequence, criterion: Criterion::All(mut all) } if all.len() == 1 => {
            all.remove(0)
        }
        other => panic!("not one criterion: {other:?}"),
    }
}

#[test]
fn commands_without_arguments_are_read_in_any_case() {
    let cases = [
        ("capability", Command::Capability),
        ("NOOP", Command::Noop),
        ("Check", Command::Check),
        ("LOGOUT", Command::Logout),
        ("STARTTLS", Command::StartTls),
        ("IDLE", Command::Idle),
        ("CLOSE ", Command::Close),
        ("UNSELECT", Command::Unselect),
        ("EXPUNGE", Command::Expunge { uids: None }),
        ("UID EXPUNGE 3000:3002", Command::Expunge { uids: Some(set("3000:3002")) }),
        ("NAMESPACE", Command::Namespace),
        ("ID NIL", Command::Identify),
        ("ID (\"name\" \"Mail\" \"version\" NIL)", Command::Identify),
        ("ENABLE CONDSTORE QRESYNC", Command::Enable(vec!["CONDSTORE".to_owned(), "QRESYNC".to_owned()])),
    ];
    for (line, expected) in cases {
        assert_eq!(command(line), expected, "{line}");
    }
}

#[test]
fn texts_are_read_as_words_quotes_and_literals() {
    for line in [
        "LOGIN anna@example.org pass]word",
        "LOGIN \"anna@example.org\" \"pass]word\"",
        "LOGIN {16}\r\nanna@example.org {9+}\r\npass]word",
    ] {
        let expected = Command::Login { user_name: "anna@example.org".to_owned(), password: "pass]word".to_owned() };
        assert_eq!(command(line), expected, "{line}");
    }

    let escaped = Command::Login { user_name: "a".to_owned(), password: "say \"hi\" \\ bye".to_owned() };
    assert_eq!(command(r#"LOGIN a "say \"hi\" \\ bye""#), escaped);
}

#[test]
fn folder_names_are_decoded() {
    assert_eq!(command("CREATE \"&U,BTFw-/x\""), Command::Create("台北/x".to_owned()));
    assert_eq!(command("DELETE inbox"), Command::Delete("INBOX".to_owned()));
    assert_eq!(
        command("RENAME Old {3}\r\nNew"),
        Command::Rename { from: "Old".to_owned(), to: "New".to_owned() }
    );
    assert_eq!(
        command("UNSUBSCRIBE Work"),
        Command::SetSubscribed { folder: "Work".to_owned(), is_subscribed: false }
    );
    assert_eq!(refusal("SELECT \"a&b\""), "The folder name is not in modified UTF-7");
}

#[test]
fn a_folder_is_opened_with_what_the_client_knows() {
    let opened = Selecting {
        folder: "INBOX".to_owned(),
        is_read_only: false,
        wants_mod_sequences: false,
        known_state: None,
    };
    assert_eq!(command("SELECT INBOX"), Command::Select(opened.clone()));
    let read_only = Selecting { is_read_only: true, wants_mod_sequences: true, ..opened.clone() };
    assert_eq!(command("EXAMINE INBOX (CONDSTORE)"), Command::Select(read_only));
    let known = |uids: Option<&str>| {
        let known = KnownState {
            uid_validity: 67_890_007,
            mod_sequence: 20_050_715_194_045_000,
            uids: uids.map(set),
        };
        Command::Select(Selecting { known_state: Some(known), ..opened.clone() })
    };
    let state = "67890007 20050715194045000";
    assert_eq!(command(&format!("SELECT INBOX (QRESYNC ({state}))")), known(None));
    assert_eq!(command(&format!("SELECT INBOX (QRESYNC ({state} 41,43:211))")), known(Some("41,43:211")));
    let with_match = format!("SELECT INBOX (QRESYNC ({state} 1:29 (5,10 15,20)))");
    assert_eq!(command(&with_match), known(Some("1:29")));
    assert_eq!(command(&format!("SELECT INBOX (QRESYNC ({state} (5,10 15,20)))")), known(None));
}

#[test]
fn folders_are_listed_the_old_and_the_extended_way() {
    let listing = |reference: &str, patterns: &[&str]| Listing {
        reference: reference.to_owned(),
        patterns: patterns.iter().map(|pattern| (*pattern).to_owned()).collect(),
        ..Listing::default()
    };
    let cases = [
        ("LIST \"\" *", listing("", &["*"])),
        ("LIST \"\" \"%\"", listing("", &["%"])),
        ("LIST ~/Mail/ %", listing("~/Mail/", &["%"])),
        ("LSUB \"\" *", Listing { is_lsub: true, only_subscribed: true, ..listing("", &["*"]) }),
        (
            "LIST (SUBSCRIBED RECURSIVEMATCH) \"\" (INBOX \"Work/%\")",
            Listing {
                only_subscribed: true,
                shows_subscribed: true,
                matches_below: true,
                ..listing("", &["INBOX", "Work/%"])
            },
        ),
        ("LIST (SPECIAL-USE) \"\" *", Listing { only_special_use: true, ..listing("", &["*"]) }),
        (
            "LIST \"\" % RETURN (SUBSCRIBED CHILDREN STATUS (MESSAGES UNSEEN))",
            Listing {
                shows_subscribed: true,
                status: vec![StatusItem::Messages, StatusItem::Unseen],
                ..listing("", &["%"])
            },
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(command(line), Command::List(expected), "{line}");
    }

    refusal("LIST (RECURSIVEMATCH) \"\" *");
    refusal("LIST (NEWEST) \"\" *");
}

#[test]
fn status_names_what_to_count() {
    let items = vec![
        StatusItem::Messages,
        StatusItem::Recent,
        StatusItem::UidNext,
        StatusItem::UidValidity,
        StatusItem::Unseen,
        StatusItem::HighestModSequence,
    ];
    let line = "STATUS Sent (MESSAGES RECENT UIDNEXT UIDVALIDITY UNSEEN HIGHESTMODSEQ)";
    assert_eq!(command(line), Command::Status { folder: "Sent".to_owned(), items });
}

#[test]
fn a_message_is_appended_with_its_flags_and_date() {
    let line = "APPEND Sent (\\Seen $Label1) \" 7-Feb-1994 21:52:25 -0800\" {11}\r\nA: b\r\n\r\nc\0d";
    let Command::Append(appending) = command(line) else {
        panic!("not an APPEND");
    };
    assert_eq!(appending.folder, "Sent");
    let flags = FlagSet { system: SystemFlags::SEEN, keywords: vec!["$Label1".to_owned()] };
    assert_eq!(appending.flags, flags);
    assert_eq!(appending.received_at, date::parse("7 Feb 1994 21:52:25 -0800"));
    assert_eq!(&appending.message[..], b"A: b\r\n\r\nc\0d");
    let Command::Append(plain) = command("APPEND INBOX {3+}\r\na\r\n") else {
        panic!("not an APPEND");
    };
    assert_eq!((plain.flags, plain.received_at), (FlagSet::default(), None));
    refusal("APPEND INBOX \"yesterday\" {1}\r\na");
}

#[test]
fn parts_of_a_message_are_named_like_in_rfc_3501() {
    let part = |label: &str, part: &str, text, marks_as_seen| ContentItem {
        label: label.to_owned(),
        part: part.to_owned(),
        text,
        partial: None,
        marks_as_seen,
    };
    let fields = |names: &[&str], is_excluding| SectionText::Fields {
        names: names.iter().map(|name| (*name).to_owned()).collect(),
        is_excluding,
    };
    let cases = [
        ("BODY[]", part("BODY[]", "", SectionText::Everything, true)),
        ("BODY.PEEK[]", part("BODY[]", "", SectionText::Everything, false)),
        ("body.peek[header]", part("BODY[HEADER]", "", SectionText::Header, false)),
        ("BODY[1.2]", part("BODY[1.2]", "1.2", SectionText::Everything, true)),
        ("BODY[4.1.MIME]", part("BODY[4.1.MIME]", "4.1", SectionText::MimeHeader, true)),
        ("BODY[4.2.HEADER]", part("BODY[4.2.HEADER]", "4.2", SectionText::Header, true)),
        ("BODY[TEXT]", part("BODY[TEXT]", "", SectionText::Text, true)),
        (
            "BODY.PEEK[HEADER.FIELDS (Date \"From\")]",
            part("BODY[HEADER.FIELDS (Date From)]", "", fields(&["Date", "From"], false), false),
        ),
        (
            "BODY[3.HEADER.FIELDS.NOT (To)]",
            part("BODY[3.HEADER.FIELDS.NOT (To)]", "3", fields(&["To"], true), true),
        ),
        ("RFC822", part("RFC822", "", SectionText::Everything, true)),
        ("RFC822.HEADER", part("RFC822.HEADER", "", SectionText::Header, false)),
        ("RFC822.TEXT", part("RFC822.TEXT", "", SectionText::Text, true)),
        (
            "BODY[2]<0.2048>",
            ContentItem {
                partial: Some(Partial { start: 0, length: 2048 }),
                ..part("BODY[2]<0>", "2", SectionText::Everything, true)
            },
        ),
    ];
    for (item, expected) in cases {
        assert_eq!(content_of(item), expected, "{item}");
    }

    for item in ["BODY[0]", "BODY[MIME]", "BODY[1.]", "BODY[X]", "BODY[1", "BODY[]<5>", "BODY[]<5.0>", "BODY.PEEK"] {
        refusal(&format!("FETCH 1 {item}"));
    }
}

#[test]
fn fetch_reads_macros_lists_and_modifiers() {
    let fast = [FetchItem::Flags, FetchItem::InternalDate, FetchItem::Size];
    assert_eq!(fetching("FETCH 1:* FAST").items, fast);
    let all = [&fast[..], &[FetchItem::Envelope]].concat();
    assert_eq!(fetching("FETCH 1 ALL").items, all);
    let full = [&all[..], &[FetchItem::BodyStructure { is_extensible: false }]].concat();
    assert_eq!(fetching("FETCH 1 FULL").items, full);
    let by_uid = Fetching {
        messages: set("1:*"),
        numbering: Numbering::Uid,
        items: vec![FetchItem::Uid, FetchItem::Flags, FetchItem::ModSequence],
        changed_since: Some(12345),
        reports_vanished: true,
    };
    assert_eq!(fetching("UID FETCH 1:* (FLAGS) (CHANGEDSINCE 12345 VANISHED)"), by_uid);
    refusal("FETCH 1:* (FLAGS) (CHANGEDSINCE 1 VANISHED)");
    refusal("UID FETCH 1:* (FLAGS) (VANISHED)");
    refusal("FETCH 1:* (FLAGS BODIES)");
    refusal("FETCH 0 FLAGS");
}

#[test]
fn flags_are_stored_in_each_way() {
    let storing = |messages: &str, numbering, mode, system, keywords: &[&str]| Storing {
        messages: set(messages),
        numbering,
        mode,
        flags: FlagSet { system, keywords: keywords.iter().map(|word| (*word).to_owned()).collect() },
        is_silent: false,
        unchanged_since: None,
    };
    let cases = [
        (
            "STORE 2:4 +FLAGS (\\Deleted)",
            storing("2:4", Numbering::Sequence, StoreMode::Add, SystemFlags::DELETED, &[]),
        ),
        (
            "UID STORE 7 -FLAGS.SILENT \\Seen $Junk",
            Storing {
                is_silent: true,
                ..storing("7", Numbering::Uid, StoreMode::Remove, SystemFlags::SEEN, &["$Junk"])
            },
        ),
        (
            "STORE 7 (UNCHANGEDSINCE 320162338) FLAGS ()",
            Storing {
                unchanged_since: Some(320_162_338),
                ..storing("7", Numbering::Sequence, StoreMode::Replace, SystemFlags::NONE, &[])
            },
        ),
    ];
    for (line, expected) in cases {
        assert_eq!(command(line), Command::Store(expected), "{line}");
    }
}

#[test]
fn messages_are_copied_and_moved() {
    let copying = |numbering, moves| {
        Command::Copy(Copying { messages: set("2:4"), numbering, folder: "Trash".to_owned(), moves })
    };
    assert_eq!(command("COPY 2:4 Trash"), copying(Numbering::Sequence, false));
    assert_eq!(command("UID COPY 2:4 Trash"), copying(Numbering::Uid, false));
    assert_eq!(command("MOVE 2:4 Trash"), copying(Numbering::Sequence, true));
    assert_eq!(command("UID MOVE 2:4 Trash"), copying(Numbering::Uid, true));
}

#[test]
fn searches_combine_criteria() {
    let header = |name: &str, text: &str| Criterion::Header { name: name.to_owned(), text: text.to_owned() };
    let day = date::parse("1 Feb 1994 00:00:00 +0000").expect("a date").date();
    let date = |field, relation| Criterion::Date { field, relation, date: day };
    let cases = [
        ("ALL", Criterion::Everything),
        ("NEW", not(Criterion::Everything)),
        ("UNSEEN", not(Criterion::Flag(SystemFlags::SEEN))),
        ("KEYWORD $Label1", Criterion::Keyword("$Label1".to_owned())),
        ("2,4:*", Criterion::Messages { set: set("2,4:*"), numbering: Numbering::Sequence }),
        ("UID 9", Criterion::Messages { set: set("9"), numbering: Numbering::Uid }),
        ("FROM \"Smith\"", header("FROM", "Smith")),
        ("HEADER Message-ID <1@x>", header("Message-ID", "<1@x>")),
        ("TEXT hello", Criterion::Words("hello".to_owned())),
        ("LARGER 1000", Criterion::LargerThan(1000)),
        ("SINCE 1-Feb-1994", date(DateField::Received, DateRelation::Since)),
        ("SENTBEFORE \"1-Feb-1994\"", date(DateField::Sent, DateRelation::Before)),
        ("ON 01-Feb-1994", date(DateField::Received, DateRelation::On)),
        ("MODSEQ 620162338", Criterion::ModifiedSince(620_162_338)),
        ("MODSEQ \"/flags/\\\\draft\" all 620162338", Criterion::ModifiedSince(620_162_338)),
        (
            "OR SEEN NOT (FLAGGED LARGER 5)",
            Criterion::Either(
                Box::new(Criterion::Flag(SystemFlags::SEEN)),
                Box::new(not(Criterion::All(vec![
                    Criterion::Flag(SystemFlags::FLAGGED),
                    Criterion::LargerThan(5),
                ]))),
            ),
        ),
    ];
    for (keys, expected) in cases {
        assert_eq!(criterion(keys), expected, "{keys}");
    }

    assert_eq!(criterion("CHARSET UTF-8 SUBJECT {5}\r\nPhở"), header("SUBJECT", "Phở"));
    assert_eq!(command("UID SEARCH CHARSET KOI8-R TEXT x"), Command::SearchInUnknownCharset);
    for keys in ["", "SOON", "SINCE yesterday", "SINCE 31-Feb-1994", "OR SEEN", "(SEEN", "LARGER -1"] {
        refusal(&format!("SEARCH {keys}"));
    }

    refusal(&format!("SEARCH {}ALL", "NOT ".repeat(200)));
}

#[test]
fn broken_commands_are_refused_with_their_tag() {
    for line in ["", "FLY", "LOGIN a", "LOGIN \"a b", "NOOP now", "UID NOOP 1", "SELECT", "FETCH 1", "COPY 1"] {
        refusal(line);
    }

    for line in ["", "\r\n", "+ NOOP\r\n", "(a) NOOP\r\n", " NOOP\r\n"] {
        let error = parse(Bytes::from(line.to_owned())).expect_err(line);
        assert_eq!(error.tag, None, "{line}");
    }
}
