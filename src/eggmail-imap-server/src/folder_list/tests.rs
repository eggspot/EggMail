use uuid::Uuid;

use super::{append_listed, append_status, listed};
use crate::command::{Command, StatusItem};
use crate::parser::parse;
use crate::service::{Folder, SpecialUse};

fn folder(name: &str, special_use: Option<SpecialUse>, is_subscribed: bool) -> Folder {
    Folder {
        id: Uuid::nil(),
        name: name.to_owned(),
        special_use,
        uid_validity: 7,
        uid_next: 12,
        message_count: 3,
        unseen_count: 1,
        is_subscribed,
        mod_sequence: 99,
    }
}

fn answers(command: &str) -> Vec<String> {
    let folders = [
        folder("INBOX", None, true),
        folder("Sent", Some(SpecialUse::Sent), true),
        folder("Work", None, false),
        folder("Work/2026", None, true),
        folder("Old/Mail", None, false),
        folder("Phở", None, false),
    ];
    let request = parse(format!("a1 {command}\r\n").into()).expect("a command");
    let Command::List(listing) = request.command else {
        panic!("not a listing");
    };
    let mut output = Vec::new();
    listed(&folders, &listing).iter().for_each(|folder| append_listed(&mut output, folder, listing.is_lsub));
    String::from_utf8(output).expect("text").lines().map(ToOwned::to_owned).collect()
}

#[test]
fn every_folder_is_listed_with_its_place_and_use() {
    let expected = [
        r#"* LIST (\HasNoChildren) "/" "INBOX""#,
        r#"* LIST (\HasNoChildren \Sent) "/" "Sent""#,
        r#"* LIST (\HasChildren) "/" "Work""#,
        r#"* LIST (\HasNoChildren) "/" "Work/2026""#,
        r#"* LIST (\NonExistent \Noselect \HasChildren) "/" "Old""#,
        r#"* LIST (\HasNoChildren) "/" "Old/Mail""#,
        r#"* LIST (\HasNoChildren) "/" "Ph&Ht8-""#,
    ];
    assert_eq!(answers("LIST \"\" *"), expected);
    assert_eq!(answers("LIST \"\" %").len(), 5);
    assert_eq!(answers("LIST Work/ %"), expected[3..4]);
    assert_eq!(answers("LIST \"\" (inbox Sent)"), expected[..2]);
}

#[test]
fn subscribed_folders_are_listed_alone() {
    let expected = [
        r#"* LSUB (\HasNoChildren) "/" "INBOX""#,
        r#"* LSUB (\HasNoChildren \Sent) "/" "Sent""#,
        r#"* LSUB (\HasNoChildren) "/" "Work/2026""#,
    ];
    assert_eq!(answers("LSUB \"\" *"), expected);
    let top = answers("LSUB \"\" %");
    assert_eq!(top.len(), 3);
    assert_eq!(top[2], r#"* LSUB (\Noselect \HasChildren) "/" "Work""#);
}

#[test]
fn an_extended_list_selects_and_explains() {
    let below = answers("LIST (SUBSCRIBED RECURSIVEMATCH) \"\" %");
    let expected = [
        r#"* LIST (\HasNoChildren \Subscribed) "/" "INBOX""#,
        r#"* LIST (\HasNoChildren \Sent \Subscribed) "/" "Sent""#,
        r#"* LIST (\HasChildren) "/" "Work" ("CHILDINFO" ("SUBSCRIBED"))"#,
    ];
    assert_eq!(below, expected);
    assert_eq!(answers("LIST (SPECIAL-USE) \"\" *"), [r#"* LIST (\HasNoChildren \Sent) "/" "Sent""#]);
    let subscribed = answers("LIST \"\" * RETURN (SUBSCRIBED)");
    assert_eq!(subscribed.iter().filter(|line| line.contains("\\Subscribed")).count(), 3);
}

#[test]
fn status_counts_what_was_asked() {
    let mut output = Vec::new();
    let items = [StatusItem::Unseen, StatusItem::Messages, StatusItem::HighestModSequence, StatusItem::UidNext];
    append_status(&mut output, &folder("Phở", None, false), &items);
    let expected = "* STATUS \"Ph&Ht8-\" (UNSEEN 1 MESSAGES 3 HIGHESTMODSEQ 99 UIDNEXT 12)\r\n";
    assert_eq!(String::from_utf8(output).expect("text"), expected);
}
