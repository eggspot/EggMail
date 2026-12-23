use eggmail_objects::{KEY_LENGTH, ObjectSealer, UnreadableObject};

const FIRST: [u8; KEY_LENGTH] = [1; KEY_LENGTH];
const SECOND: [u8; KEY_LENGTH] = [2; KEY_LENGTH];

fn sealer(keys: &[(i64, [u8; KEY_LENGTH])]) -> ObjectSealer {
    ObjectSealer::new(keys.iter().map(|(id, key)| (*id, key.as_slice()))).expect("usable keys")
}

#[test]
fn a_sealed_object_opens_to_what_went_in() {
    let sealer = sealer(&[(1, FIRST)]);
    for content in [Vec::new(), b"Subject: hi\r\n\r\nHello".to_vec(), vec![7; 3 * 1024 * 1024]] {
        let sealed = sealer.seal("mail/a", &content);
        assert!(content.is_empty() || !sealed.windows(content.len()).any(|part| part == content));
        assert_eq!(sealer.open("mail/a", &sealed).expect("readable"), content);
    }
}

#[test]
fn the_same_content_is_sealed_differently_every_time() {
    let sealer = sealer(&[(1, FIRST)]);
    assert_ne!(sealer.seal("mail/a", b"Hello"), sealer.seal("mail/a", b"Hello"));
}

#[test]
fn old_keys_still_open_and_the_newest_one_seals() {
    let old = sealer(&[(1, FIRST)]);
    let both = sealer(&[(2, SECOND), (1, FIRST)]);
    assert_eq!((old.newest_key(), both.newest_key()), (1, 2));
    assert_eq!(both.open("k", &old.seal("k", b"old")).expect("readable"), "old");
    assert_eq!(old.open("k", &both.seal("k", b"new")), Err(UnreadableObject::UnknownKey(2)));
}

#[test]
fn an_object_that_was_changed_or_swapped_is_not_opened() {
    let sealer = sealer(&[(1, FIRST)]);
    let sealed = sealer.seal("mail/a", b"Hello");
    assert_eq!(sealer.open("mail/b", &sealed), Err(UnreadableObject::Damaged));
    for position in [0, sealed.len() / 2, sealed.len() - 1] {
        let mut changed = sealed.clone();
        changed[position] ^= 1;
        assert_eq!(sealer.open("mail/a", &changed), Err(UnreadableObject::Damaged), "{position}");
    }

    for length in 0..sealed.len() {
        assert_eq!(sealer.open("mail/a", &sealed[..length]), Err(UnreadableObject::Damaged), "{length}");
    }
}

#[test]
fn a_key_of_the_wrong_length_or_none_at_all_is_refused() {
    assert!(ObjectSealer::new([(1, [0; 31].as_slice())]).is_none());
    assert!(ObjectSealer::new([]).is_none());
}
