use std::net::IpAddr;
use std::sync::Arc;

use eggmail_smtp_server::MemoryBudget;
use eggmail_smtp_server::memory::{MemoryShare, NetworkBudgets};

fn address(text: &str) -> IpAddr {
    text.parse().expect("an address")
}

#[test]
fn a_reservation_is_refused_over_the_limit_and_given_back_exactly() {
    let budget = Arc::new(MemoryBudget::new(55_000));
    let share = MemoryShare::new(Arc::clone(&budget), None, None, address("192.0.2.1"));
    let mut reservation = share.nothing_reserved();
    assert!(reservation.grow_to(16_384) && reservation.grow_to(49_152) && reservation.grow_to(10));
    assert_eq!((reservation.bytes(), budget.used()), (49_152, 49_152));
    assert!(!reservation.grow_to(55_001));
    assert_eq!(budget.used(), 49_152);
    assert!(share.reserve(5_849).is_none());
    assert!(share.reserve(5_848).is_some());
    drop(reservation);
    assert_eq!(budget.used(), 0);
}

#[test]
fn a_refusal_by_one_part_gives_back_the_others() {
    let server = Arc::new(MemoryBudget::new(100_000));
    let listener = Arc::new(MemoryBudget::new(60_000));
    let networks = Arc::new(NetworkBudgets::new(55_000));
    let share_of = |client: &str| {
        MemoryShare::new(
            Arc::clone(&server),
            Some(Arc::clone(&listener)),
            Some(Arc::clone(&networks)),
            address(client),
        )
    };
    let neighbours = [share_of("2001:db8::1"), share_of("2001:db8::2")];
    let first = neighbours[0].reserve(49_152);
    assert!(first.is_some());
    assert!(neighbours[1].reserve(16_384).is_none());
    assert_eq!((server.used(), listener.used()), (49_152, 49_152));
    assert!(share_of("192.0.2.1").reserve(10_848).is_some());
    assert!(share_of("192.0.2.1").reserve(10_849).is_none());
    drop(first);
    assert_eq!((server.used(), listener.used()), (0, 0));
    assert!(neighbours[1].reserve(55_000).is_some());
}
