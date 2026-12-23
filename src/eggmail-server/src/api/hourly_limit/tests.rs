use std::net::IpAddr;
use std::time::Duration;

use super::HourlyLimit;

const MOST: usize = 100;

#[test]
fn one_network_takes_only_so_much_in_an_hour() {
    let limit = HourlyLimit::new(MOST, "Too many. Try again later.");
    let address = |text: &str| text.parse::<IpAddr>().expect("an address");
    let start = Duration::from_secs(10);
    for _ in 0..MOST {
        limit.take(address("2001:db8::1"), start).expect("there is room");
    }

    let refusal = limit.take(address("2001:db8::2"), start).expect_err("the network has had its share");
    assert_eq!(refusal.detail, "Too many. Try again later.");
    assert_eq!(refusal.retry_after, Some(Duration::from_secs(3600 - 10)));
    limit.take(address("2001:db8:0:1::1"), start).expect("another network has its own share");
    limit.take(address("192.0.2.1"), start).expect("another network has its own share");
    limit.take(address("2001:db8::2"), Duration::from_secs(3600)).expect("the next hour begins anew");
}
