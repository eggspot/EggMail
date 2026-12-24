use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use eggmail_server::bounces::lookup_budget::{LookupBudget, MAX_TRACKED_CLIENTS, PER_CLIENT_AND_SECOND, PER_SECOND};
use eggmail_testkit::ManualClock;

use crate::stores::START;

const SECOND: Duration = Duration::from_secs(1);

fn budget() -> (LookupBudget, Arc<ManualClock>) {
    let clock = Arc::new(ManualClock::starting_at(START));
    (LookupBudget::new(clock.clone()), clock)
}

fn client(number: u32) -> IpAddr {
    IpAddr::V4(Ipv4Addr::from(0x0A00_0000 + number))
}

fn granted(budget: &LookupBudget, clients: impl IntoIterator<Item = u32>) -> usize {
    clients.into_iter().filter(|number| budget.try_spend(client(*number))).count()
}

#[test]
fn a_client_gets_ten_lookups_each_second() {
    let (budget, clock) = budget();
    assert_eq!(granted(&budget, [1; 50]), PER_CLIENT_AND_SECOND as usize);
    assert!(budget.try_spend(client(2)));
    clock.advance(SECOND);
    assert!(budget.try_spend(client(1)));
}

#[test]
fn an_ipv6_network_is_one_client() {
    let (budget, _) = budget();
    let address = |host| IpAddr::V6(Ipv6Addr::new(0x2001, 0xDB8, 0, 1, 0, 0, 0, host));
    let spent = (0..50).filter(|host| budget.try_spend(address(*host))).count();
    assert_eq!(spent, PER_CLIENT_AND_SECOND as usize);
}

#[test]
fn a_client_over_its_share_does_not_use_up_the_share_of_the_others() {
    let (budget, _) = budget();
    assert_eq!(granted(&budget, [1; 1000]), PER_CLIENT_AND_SECOND as usize);
    assert_eq!(granted(&budget, 2..502), (PER_SECOND - PER_CLIENT_AND_SECOND) as usize);
}

#[test]
fn the_server_makes_two_hundred_lookups_each_second() {
    let (budget, clock) = budget();
    for _ in 0..2 {
        assert_eq!(granted(&budget, 0..1000), PER_SECOND as usize);
        clock.advance(SECOND);
    }
}

#[test]
fn the_table_of_clients_forgets_earlier_seconds_only_when_it_is_full() {
    let (budget, clock) = budget();
    assert_eq!(granted(&budget, 0..100), 100);
    clock.advance(5 * SECOND);
    assert!(budget.try_spend(client(1000)));
    assert_eq!(budget.tracked_clients(), 101);

    let mut next = 2000;
    while budget.tracked_clients() < MAX_TRACKED_CLIENTS {
        clock.advance(SECOND);
        let room = u32::try_from(MAX_TRACKED_CLIENTS - budget.tracked_clients()).expect("a small number");
        granted(&budget, next..next + room.min(PER_SECOND));
        next += PER_SECOND;
    }

    clock.advance(SECOND);
    assert!(budget.try_spend(client(1)));
    clock.advance(SECOND);
    assert!(budget.try_spend(client(1_000_000)));
    assert_eq!(budget.tracked_clients(), 1);
}

#[test]
fn threads_together_never_get_more_than_the_budget() {
    for _ in 0..100 {
        let (budget, _) = budget();
        let total = AtomicU32::new(0);
        std::thread::scope(|scope| {
            for thread in 0..16 {
                let (budget, total) = (&budget, &total);
                scope.spawn(move || {
                    let mine = granted(budget, (0..40).map(|number| thread * 100 + number));
                    total.fetch_add(u32::try_from(mine).expect("a small number"), Ordering::Relaxed);
                });
            }
        });
        assert_eq!(total.into_inner(), PER_SECOND);
    }
}
