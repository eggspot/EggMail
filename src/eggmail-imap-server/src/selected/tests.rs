use uuid::Uuid;

use super::{NoSuchMessage, SelectedFolder, uids_removed_before};
use crate::command::{NumberSet, Numbering};
use crate::flags::FlagSet;
use crate::service::{Folder, MessageState, UidSelection};

fn selected(uids: &[u32]) -> SelectedFolder {
    let folder = Folder {
        id: Uuid::nil(),
        name: "INBOX".to_owned(),
        special_use: None,
        uid_validity: 1,
        uid_next: 100,
        message_count: 0,
        unseen_count: 0,
        is_subscribed: true,
        mod_sequence: 10,
    };
    SelectedFolder::new(&folder, false, uids.to_vec())
}

fn state(uid: u32, mod_sequence: u64) -> MessageState {
    MessageState { uid, id: Uuid::from_u128(uid.into()), mod_sequence, flags: FlagSet::default() }
}

fn set(text: &str) -> NumberSet {
    NumberSet::parse(text).expect("a set of numbers")
}

#[test]
fn messages_are_found_by_number_and_by_uid() {
    let folder = selected(&[3, 5, 8, 9]);
    let cases: [(&str, Numbering, &[u32]); 7] = [
        ("1:2", Numbering::Sequence, &[3, 5]),
        ("*", Numbering::Sequence, &[9]),
        ("4,1", Numbering::Sequence, &[3, 9]),
        ("4:8", Numbering::Uid, &[5, 8]),
        ("20:*", Numbering::Uid, &[9]),
        ("1,2", Numbering::Uid, &[]),
        ("1:*", Numbering::Uid, &[3, 5, 8, 9]),
    ];
    for (text, numbering, expected) in cases {
        assert_eq!(folder.uids_of(&set(text), numbering).as_deref(), Ok(expected), "{text}");
    }

    assert_eq!(folder.uids_of(&set("5"), Numbering::Sequence), Err(NoSuchMessage));
    assert_eq!(selected(&[]).uids_of(&set("1:*"), Numbering::Uid), Ok(Vec::new()));
    assert_eq!(selected(&[]).uids_of(&set("*"), Numbering::Sequence), Ok(Vec::new()));
}

#[test]
fn neighbours_are_asked_for_as_a_range() {
    let folder = selected(&[3, 5, 8, 9]);
    assert_eq!(folder.selections(&[3, 5, 8, 9], 10), [UidSelection::Range(3..=9)]);
    let halves = [UidSelection::Range(3..=5), UidSelection::Range(8..=9)];
    assert_eq!(folder.selections(&[3, 5, 8, 9], 2), halves);
    assert_eq!(folder.selections(&[3, 8], 10), [UidSelection::Listed(vec![3, 8])]);
    assert!(folder.selections(&[], 10).is_empty());
}

#[test]
fn a_long_list_with_gaps_is_asked_for_in_parts() {
    let uids: Vec<u32> = (1..=5000).collect();
    let odd: Vec<u32> = uids.iter().copied().filter(|uid| uid % 2 == 1).collect();
    let selections = selected(&uids).selections(&odd, 10_000);
    let lengths: Vec<usize> = selections
        .iter()
        .map(|selection| match selection {
            UidSelection::Listed(uids) => uids.len(),
            UidSelection::Range(range) => panic!("a range: {range:?}"),
        })
        .collect();
    assert_eq!(lengths, [1000, 1000, 500]);
}

#[test]
fn removed_messages_are_reported_from_the_end() {
    let mut folder = selected(&[3, 5, 8, 9]);
    assert_eq!(folder.remove(vec![9, 3, 4, 9]), [(4, 9), (1, 3)]);
    assert_eq!(folder.uids(), [5, 8]);
    assert_eq!(folder.sequence_of(8), Some(2));
    assert_eq!(folder.uids_missing_in(&[state(8, 1)]), [5]);
}

#[test]
fn a_change_the_client_made_itself_is_not_repeated() {
    let mut folder = selected(&[3, 5, 8]);
    folder.note_reported(&[state(3, 20), state(5, 21)]);
    let (has_new, changed) = folder.take_changes(vec![state(3, 20), state(5, 22), state(8, 23), state(9, 24)]);
    assert!(has_new);
    assert_eq!(changed, [state(5, 22), state(8, 23)]);
    assert_eq!(folder.uids(), [3, 5, 8, 9]);
    let (has_new, changed) = folder.take_changes(vec![state(3, 20)]);
    assert!(!has_new);
    assert_eq!(changed, [state(3, 20)]);
}

#[test]
fn a_returning_client_learns_which_messages_are_gone() {
    let present = [2, 5, 6];
    let cases = [
        (None, Some(vec![1, 3, 9]), vec![1, 3, 9]),
        (Some("1:3"), Some(vec![1, 3, 9]), vec![1, 3]),
        (None, None, vec![1, 3, 4, 7, 8, 9]),
        (Some("4:7"), None, vec![4, 7]),
        (Some("1:4000000000"), None, vec![1, 3, 4, 7, 8, 9]),
    ];
    for (known, removed, expected) in cases {
        assert_eq!(uids_removed_before(known.map(set).as_ref(), 10, &present, removed), expected);
    }

    assert_eq!(uids_removed_before(None, 1, &[], None), Vec::<u32>::new());
}
