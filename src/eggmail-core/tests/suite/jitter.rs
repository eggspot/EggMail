use std::time::Duration;

use eggmail_core::Jitter;

const DELAY: Duration = Duration::from_secs(100);

#[test]
fn a_delay_is_spread_around_itself() {
    for (drawn, expected) in [(0.0, 80), (0.5, 100), (0.75, 110)] {
        assert_eq!(Jitter::fixed(drawn).spread(DELAY, 0.2).as_secs_f64().round(), f64::from(expected));
    }
    assert_eq!(Jitter::fixed(0.0).spread(DELAY, 0.0), DELAY);
}

#[test]
fn an_extra_wait_is_drawn_up_to_its_longest() {
    assert_eq!(Jitter::fixed(0.0).up_to(DELAY), Duration::ZERO);
    assert_eq!(Jitter::fixed(0.25).up_to(DELAY), Duration::from_secs(25));
}

#[test]
fn random_draws_stay_within_bounds_and_differ() {
    let jitter = Jitter::default();
    let delays: Vec<Duration> = (0..1_000).map(|_| jitter.spread(DELAY, 0.1)).collect();
    assert!(delays.iter().all(|delay| (89.999..=110.001).contains(&delay.as_secs_f64())));
    assert!(delays.iter().any(|delay| *delay < DELAY) && delays.iter().any(|delay| *delay > DELAY));
}
