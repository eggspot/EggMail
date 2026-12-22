use eggmail_dsn::{BounceTokens, ForwardHopMarker, InvalidKeyRing, KeyRing, SenderRewriter};
use uuid::Uuid;

use crate::support::{NOW, counting_key, fresh_ring, ring};

#[test]
fn a_ring_that_could_not_sign_is_refused_with_the_reason() {
    let good = || KeyRing::generate_key();
    let cases = [
        (vec![], 1, InvalidKeyRing::NoActiveKey(1)),
        (vec![(2, good())], 3, InvalidKeyRing::NoActiveKey(3)),
        (vec![(1, vec![7; 15])], 1, InvalidKeyRing::KeyTooShort(1)),
        (vec![(16, good())], 16, InvalidKeyRing::IdOutOfRange(16)),
        (vec![(4, good()), (4, good())], 4, InvalidKeyRing::RepeatedId(4)),
    ];
    for (keys, active_id, reason) in cases {
        assert_eq!(KeyRing::new(&keys, active_id).err(), Some(reason));
        assert!(!reason.to_string().is_empty());
    }

    assert!(KeyRing::new(&[(0, vec![7; 16]), (15, good())], 15).is_ok());
}

#[test]
fn a_generated_key_is_long_and_never_the_same() {
    let (first, second) = (KeyRing::generate_key(), KeyRing::generate_key());
    assert_eq!((first.len(), second.len()), (32, 32));
    assert_ne!(first, second);
}

#[test]
fn a_refused_replacement_leaves_the_ring_as_it_was() {
    let key = KeyRing::generate_key();
    let ring = ring(&[(2, key.clone())], 2);
    assert_eq!(ring.replace(&[(2, key)], 3), Err(InvalidKeyRing::NoActiveKey(3)));
    assert_eq!((ring.active_id(), ring.key_ids()), (2, vec![2]));
}

#[test]
fn a_ring_shown_for_debugging_does_not_show_its_keys() {
    let shown = format!("{:?}", ring(&[(3, vec![0xAB; 32])], 3));
    assert_eq!(shown, "KeyRing { active_id: 3, key_ids: [3], .. }");
}

#[test]
fn known_keys_give_known_tokens() {
    let ring = ring(&[(1, counting_key())], 1);
    let tenant = Uuid::parse_str("0199d6a1-7c00-7abc-8def-0123456789ab").expect("a valid id");
    let domain = Uuid::parse_str("0199d6a1-7c01-7111-9222-333344445555").expect("a valid id");
    let tokens = BounceTokens::new(ring.clone());
    assert_eq!(
        tokens.local_part(tenant, domain, NOW, None),
        "b+ceaztvvbpqahvpen54asgrlhrgvqdgowuf6ac4irabpta75abtt4ddimvm"
    );
    assert_eq!(
        tokens.local_part(tenant, domain, NOW, Some("dest.example")),
        "b+eeaztvvbpqahvpen54asgrlhrgvqdgowuf6ac4irabptbs7y5i2vkk5etcml6"
    );

    let rewriter = SenderRewriter::new(ring.clone(), 21).expect("a valid age");
    assert_eq!(
        rewriter.local_part("sender.test", "Bob.Smith+tag", NOW),
        "SRS0=5jxi7dlc=ic=sender.test=bob.smith+tag"
    );
    assert_eq!(
        rewriter.local_part("sender.test", "björn", NOW),
        "SRS0=t7yctte4=ic=x=0db07a5725721c879b79b924ef287e08"
    );

    let body_hash = ForwardHopMarker::body_hash(b"body\r\n");
    assert_eq!(body_hash, "0a4e52a11356529491e17d023afed1e6e6f6a544ed97ac73e1d4c5cfefa38b83");
    assert_eq!(ForwardHopMarker::new(ring).value(2, &body_hash), "2; d6d23cd9bd6995cf");
}

#[test]
fn everything_signed_follows_the_ring_through_a_rotation() {
    let (old_key, new_key) = (KeyRing::generate_key(), KeyRing::generate_key());
    let shared = ring(&[(1, old_key.clone())], 1);
    let rewriter = SenderRewriter::new(shared.clone(), 21).expect("a valid age");
    let marker = ForwardHopMarker::new(shared.clone());
    let body_hash = ForwardHopMarker::body_hash(b"body\r\n");
    let old_address = rewriter.local_part("sender.test", "bob", NOW);
    let old_marker = marker.value(1, &body_hash);

    shared.replace(&[(1, old_key), (2, new_key.clone())], 2).expect("a valid ring");
    let new_only = ring(&[(2, new_key.clone())], 2);
    let new_address = rewriter.local_part("sender.test", "bob", NOW);
    let expected = SenderRewriter::new(new_only.clone(), 21).expect("a valid age");
    assert_eq!(new_address, expected.local_part("sender.test", "bob", NOW));
    assert_eq!(marker.value(1, &body_hash), ForwardHopMarker::new(new_only).value(1, &body_hash));
    assert!(rewriter.verify(&old_address, NOW) && rewriter.verify(&new_address, NOW));
    assert_eq!(marker.verify(&old_marker, &body_hash), Some(1));

    shared.replace(&[(2, new_key)], 2).expect("a valid ring");
    assert!(!rewriter.verify(&old_address, NOW));
    assert!(rewriter.verify(&new_address, NOW));
    assert_eq!(marker.verify(&old_marker, &body_hash), None);
}

#[test]
fn two_rings_never_sign_alike() {
    let address = |ring| {
        let rewriter = SenderRewriter::new(ring, 21).expect("a valid age");
        rewriter.local_part("sender.test", "bob", NOW)
    };
    assert_ne!(address(fresh_ring()), address(fresh_ring()));
}
