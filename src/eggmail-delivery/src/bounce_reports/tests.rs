use uuid::Uuid;

use super::idempotency_key_of;

#[test]
fn the_same_failed_deliveries_always_have_the_same_key_and_others_have_another() {
    let [first, second, third] = [1, 2, 3].map(Uuid::from_u128);
    let key = idempotency_key_of(vec![first, second]);
    assert_eq!(idempotency_key_of(vec![second, first]), key);
    assert_ne!(idempotency_key_of(vec![first, third]), key);
    assert_ne!(idempotency_key_of(vec![first]), key);
    let digits = key.strip_prefix("eggmail-dsn:").expect("a prefix of its own");
    assert_eq!(digits.len(), 32);
    assert!(digits.bytes().all(|digit| digit.is_ascii_hexdigit()), "{key}");
}
