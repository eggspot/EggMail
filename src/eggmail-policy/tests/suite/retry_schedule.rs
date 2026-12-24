use std::sync::Mutex;
use std::time::Duration;

use eggmail_core::Jitter;
use eggmail_policy::retry_after::hinted_delay;
use eggmail_policy::{DeliveryClass, RemoteReply, RetryDecision, RetryOptions, RetrySchedule, SmtpStage, classify};
use eggmail_testkit::Random;
use time::OffsetDateTime;

use crate::support::{DAY, HOUR, MINUTE, NOW, SECOND};

const LOCAL_ERROR: RemoteReply<'_> = reply(451, "4.3.0", "local error");

const fn reply<'a>(code: u16, enhanced_code: &'a str, text: &'a str) -> RemoteReply<'a> {
    RemoteReply { code, enhanced_code: Some(enhanced_code), text }
}

fn schedule(options: RetryOptions, jitter: Jitter) -> RetrySchedule {
    RetrySchedule::new(options, jitter).expect("valid options")
}

fn without_jitter() -> RetrySchedule {
    schedule(RetryOptions::default(), Jitter::fixed(0.5))
}

fn with_random_jitter(seed: u64) -> RetrySchedule {
    let random = Mutex::new(Random::new(seed));
    let draw = move || random.lock().expect("not poisoned").below(1_000_000) as f64 / 1_000_000.0;
    schedule(RetryOptions::default(), Jitter::drawing(draw))
}

fn decide(
    schedule: &RetrySchedule,
    attempts_made: i64,
    now: OffsetDateTime,
    expires_at: OffsetDateTime,
    reply: &RemoteReply<'_>,
) -> RetryDecision {
    let class = classify(reply, SmtpStage::EndOfData).class;
    schedule.next_attempt(attempts_made, now, expires_at, class, Some(reply))
}

fn delay(schedule: &RetrySchedule, attempts_made: i64, reply: &RemoteReply<'_>) -> Duration {
    waited(decide(schedule, attempts_made, NOW, NOW + 365 * DAY, reply))
}

fn waited(decision: RetryDecision) -> Duration {
    match decision {
        RetryDecision::At(next) => Duration::try_from(next - NOW).expect("a retry lies in the future"),
        RetryDecision::Expire => panic!("the delivery expired"),
    }
}

fn assert_close(actual: Duration, expected: Duration) {
    assert!(actual.abs_diff(expected) <= SECOND / 2, "{actual:?} is not close to {expected:?}");
}

#[test]
fn delays_climb_a_ladder_and_then_repeat() {
    let schedule = without_jitter();
    let minutes = [2, 5, 15, 30, 60, 120, 240, 240, 240, 240];
    for (attempts_made, expected) in (1..).zip(minutes) {
        assert_eq!(schedule.base_delay(attempts_made), expected * MINUTE);
    }
    assert_eq!(schedule.base_delay(1_000), 4 * HOUR);
    assert_eq!(schedule.base_delay(0), 2 * MINUTE);
}

#[test]
fn the_next_attempt_is_one_delay_from_now() {
    let decision = decide(&without_jitter(), 2, NOW, NOW + 5 * DAY, &LOCAL_ERROR);
    assert_eq!(decision, RetryDecision::At(NOW + 5 * MINUTE));
}

#[test]
fn jitter_moves_a_delay_by_up_to_a_tenth() {
    for (drawn, expected) in [(0.0, 810), (0.5, 900), (0.999_999, 990)] {
        let schedule = schedule(RetryOptions::default(), Jitter::fixed(drawn));
        assert_close(delay(&schedule, 3, &LOCAL_ERROR), expected * SECOND);
    }
}

#[test]
fn jitter_stays_within_bounds_at_every_attempt() {
    let schedule = with_random_jitter(42);
    for attempts_made in 1..=60 {
        let base = schedule.base_delay(attempts_made);
        for _ in 0..50 {
            let delay = delay(&schedule, attempts_made, &LOCAL_ERROR);
            assert!(delay >= base.mul_f64(0.899) && delay <= base.mul_f64(1.101), "{attempts_made}: {delay:?}");
        }
    }
}

#[test]
fn delays_never_shrink_and_never_exceed_four_hours() {
    let schedule = without_jitter();
    let delays: Vec<Duration> = (1..=500).map(|attempts_made| schedule.base_delay(attempts_made)).collect();
    assert!(delays.is_sorted());
    assert_eq!(delays.last(), Some(&(4 * HOUR)));
}

#[test]
fn a_five_day_lifetime_holds_about_thirty_attempts() {
    let schedule = without_jitter();
    let expires_at = NOW + 5 * DAY;
    let mut now = NOW;
    let mut attempts = 1;
    while let RetryDecision::At(next) = decide(&schedule, attempts, now, expires_at, &LOCAL_ERROR) {
        assert!(next > now && next < expires_at);
        now = next;
        attempts += 1;
    }
    assert!((25..=40).contains(&attempts), "{attempts}");
}

#[test]
fn nothing_is_ever_scheduled_at_or_after_the_expiry() {
    let schedule = with_random_jitter(7);
    let mut random = Random::new(1234);
    let texts = ["x", "greylisted", "rate limit exceeded", "try again in 3 hours"];
    for _ in 0..eggmail_testkit::accelerated::scaled(5_000) {
        let now = NOW + u32::try_from(random.below(10_000)).expect("small") * MINUTE;
        let lifetime = i64::try_from(random.below(3_600 + 3 * 86_400)).expect("small") - 3_600;
        let expires_at = now + time::Duration::seconds(lifetime);
        let reply = reply(*random.pick(&[421, 450]), random.pick(&["4.7.0", "4.2.0"]), random.pick(&texts));
        let attempts_made = i64::try_from(random.in_range(1..40)).expect("small");
        if let RetryDecision::At(next) = decide(&schedule, attempts_made, now, expires_at, &reply) {
            assert!(next > now && next < expires_at, "next {next}, now {now}, expiry {expires_at}");
        }
    }
}

#[test]
fn a_delivery_expires_when_its_lifetime_is_over() {
    let schedule = without_jitter();
    let decide = |now| schedule.next_attempt(1, now, NOW, DeliveryClass::Transient, None);
    assert_eq!(decide(NOW), RetryDecision::Expire);
    assert_eq!(decide(NOW + SECOND), RetryDecision::Expire);
    assert_ne!(decide(NOW - 10 * MINUTE), RetryDecision::Expire);
}

#[test]
fn a_last_attempt_is_made_just_before_the_expiry() {
    let schedule = without_jitter();
    let expires_at = NOW + 10 * MINUTE;
    assert_eq!(decide(&schedule, 5, NOW, expires_at, &LOCAL_ERROR), RetryDecision::At(expires_at - MINUTE));
    assert_eq!(decide(&schedule, 5, NOW, NOW + 100 * SECOND, &LOCAL_ERROR), RetryDecision::Expire);
    assert_ne!(decide(&schedule, 5, NOW, NOW + 121 * SECOND, &LOCAL_ERROR), RetryDecision::Expire);
}

#[test]
fn the_last_attempt_can_be_turned_off() {
    let options = RetryOptions { final_attempt_margin: Duration::ZERO, ..RetryOptions::default() };
    let schedule = schedule(options, Jitter::fixed(0.5));
    assert_eq!(decide(&schedule, 5, NOW, NOW + 10 * MINUTE, &LOCAL_ERROR), RetryDecision::Expire);
}

#[test]
fn a_connection_problem_is_retried_sooner_the_first_time_only() {
    let schedule = without_jitter();
    let closing = RemoteReply { code: 421, enhanced_code: None, text: "closing channel" };
    assert_eq!(delay(&schedule, 1, &closing), MINUTE);
    assert_eq!(delay(&schedule, 1, &reply(451, "4.4.2", "bad connection")), MINUTE);
    assert_eq!(delay(&schedule, 2, &closing), 5 * MINUTE);
    assert_eq!(delay(&schedule, 1, &LOCAL_ERROR), 2 * MINUTE);
    let without_reply = schedule.next_attempt(1, NOW, NOW + 5 * DAY, DeliveryClass::Transient, None);
    assert_eq!(waited(without_reply), MINUTE);
}

#[test]
fn greylisted_mail_is_tried_again_in_five_to_fifteen_minutes() {
    let greylisted = reply(450, "4.2.0", "Recipient address rejected: Greylisted, please try again later");
    for attempts_made in [1, 2, 3, 4, 7, 20] {
        for drawn in [0.0, 0.25, 0.5, 0.75, 0.9999] {
            let schedule = schedule(RetryOptions::default(), Jitter::fixed(drawn));
            let delay = delay(&schedule, attempts_made, &greylisted);
            assert!((5 * MINUTE..=15 * MINUTE).contains(&delay), "attempt {attempts_made}: {delay:?}");
        }
    }
}

#[test]
fn throttled_mail_waits_longer_than_usual() {
    let schedule = without_jitter();
    let throttled = reply(421, "4.7.0", "Try again later, rate limited");
    for (attempts_made, expected) in [(1, 10 * MINUTE), (3, 30 * MINUTE), (7, 8 * HOUR), (30, 8 * HOUR)] {
        assert_eq!(delay(&schedule, attempts_made, &throttled), expected);
    }
    let without_reply = schedule.next_attempt(3, NOW, NOW + 5 * DAY, DeliveryClass::TransientThrottle, None);
    assert_eq!(waited(without_reply), 30 * MINUTE);
}

#[test]
fn a_hint_of_the_server_lengthens_the_delay_within_bounds() {
    let schedule = without_jitter();
    let cases = [
        (2, "Please try again in 20 minutes", 20 * MINUTE),
        (2, "rate limited, Retry-After: 1800", 30 * MINUTE),
        (2, "Greylisted, try again in 600 seconds", 10 * MINUTE),
        (5, "try again in 90 seconds", HOUR),
        (1, "try again in 48 hours", 4 * HOUR),
        (1, "try again in 1 seconds", 2 * MINUTE),
    ];
    for (attempts_made, text, expected) in cases {
        assert_close(delay(&schedule, attempts_made, &reply(451, "4.3.0", text)), expected);
    }
}

#[test]
fn jitter_never_undercuts_a_hint() {
    let schedule = schedule(RetryOptions::default(), Jitter::fixed(0.0));
    assert_eq!(delay(&schedule, 1, &reply(451, "4.3.0", "try again in 2 minutes")), 2 * MINUTE);
}

#[test]
fn a_configured_ladder_replaces_the_default_one() {
    let options = RetryOptions {
        delays: vec![10 * SECOND, 20 * SECOND],
        repeat_interval: 30 * SECOND,
        first_connection_retry_delay: 5 * SECOND,
        ..RetryOptions::default()
    };
    let schedule = schedule(options, Jitter::fixed(0.5));
    for (attempts_made, expected) in [(1, 10), (2, 20), (3, 30), (9, 30)] {
        assert_eq!(schedule.base_delay(attempts_made), expected * SECOND);
    }
    let without_reply = schedule.next_attempt(1, NOW, NOW + DAY, DeliveryClass::Transient, None);
    assert_eq!(waited(without_reply), 5 * SECOND);
}

#[test]
fn impossible_options_are_refused() {
    let default = RetryOptions::default;
    let refused = [
        RetryOptions { delays: Vec::new(), ..default() },
        RetryOptions { delays: vec![Duration::ZERO], ..default() },
        RetryOptions { jitter_share: 1.5, ..default() },
        RetryOptions { jitter_share: f64::NAN, ..default() },
        RetryOptions { throttle_multiplier: 0.5, ..default() },
        RetryOptions { greylist_max_delay: MINUTE, ..default() },
        RetryOptions { max_hint: SECOND, ..default() },
        RetryOptions { repeat_interval: Duration::ZERO, ..default() },
    ];
    for options in refused {
        assert!(RetrySchedule::new(options.clone(), Jitter::default()).is_err(), "{options:?}");
    }
}

#[test]
fn hints_are_read_from_many_wordings() {
    let cases = [
        ("Retry-After: 120", 120),
        ("retry-after:120", 120),
        ("Please retry after 5 minutes.", 300),
        ("try again in 60 seconds", 60),
        ("Try again in about 10 min", 600),
        ("try again after 2 hours", 7_200),
        ("come back in 15 mins", 900),
        ("please wait 30 secs before retrying", 30),
        ("Greylisted for 5 minutes: try again in 5m", 300),
        ("try again in 1 day", 86_400),
        ("try again in 999999999 days", 30 * 86_400),
    ];
    for (text, seconds) in cases {
        assert_eq!(hinted_delay(text), Some(Duration::from_secs(seconds)), "{text}");
    }
}

#[test]
fn text_without_a_hint_gives_none() {
    let texts = [
        "",
        "try again later",
        "service unavailable",
        "try again in a while",
        "retry after the weekend. 5 minutes",
        "please wait 30 parsecs",
        "wait",
    ];
    for text in texts {
        assert_eq!(hinted_delay(text), None, "{text}");
    }
}

#[test]
fn hostile_text_never_breaks_the_hint_reader() {
    let mut random = Random::new(99);
    for _ in 0..eggmail_testkit::accelerated::scaled(5_000) {
        let text = format!("{}try again in {}", random.any_text(20), random.any_text(40));
        assert!(hinted_delay(&text).is_none_or(|delay| delay <= 30 * DAY), "{text:?}");
    }
}
