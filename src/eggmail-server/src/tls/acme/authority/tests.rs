use std::time::Duration;

use super::delay_after;

const FIRST_POLL: Duration = Duration::from_millis(200);

#[test]
fn polls_slow_down_to_one_every_three_seconds() {
    let delays: Vec<_> = (0..7).map(|poll| delay_after(poll, FIRST_POLL, None).as_millis()).collect();
    assert_eq!(delays, [200, 400, 800, 1600, 3000, 3000, 3000]);
}

#[test]
fn a_wait_the_authority_asks_for_is_followed_up_to_ten_seconds() {
    for (asked, expected) in [(0, 200), (2, 2000), (10, 10_000), (900, 10_000)] {
        let delay = delay_after(0, FIRST_POLL, Some(Duration::from_secs(asked)));
        assert_eq!(delay.as_millis(), expected, "{asked} s asked");
    }
}
