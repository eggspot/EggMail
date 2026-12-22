use std::time::Duration;

use eggmail_core::jitter::Jitter;
use eggmail_server::tls::acme::authority::RenewalSuggestion;
use eggmail_server::tls::acme::error::AcmeError;
use eggmail_server::tls::acme::renewal_advice::{RenewalAdvice, RenewalRules, RenewalWindow};
use serde_json::json;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::stores::{DAY, HOUR, MINUTE, START};

const THUMBPRINT: &str = "ab12";
const SECOND: Duration = Duration::from_secs(1);
const RULES: RenewalRules = RenewalRules { renew_at_remaining_share: 1.0 / 3.0, check_interval: HOUR };

fn suggestion(start: OffsetDateTime, end: OffsetDateTime) -> RenewalSuggestion {
    let text = |time: OffsetDateTime| time.format(&Rfc3339).expect("a time");
    let info = json!({ "suggestedWindow": { "start": text(start), "end": text(end) } });
    RenewalSuggestion { info: serde_json::from_value(info).expect("renewal information"), ask_again_after: None }
}

fn explained(url: &str) -> RenewalSuggestion {
    let mut suggestion = suggestion(START, START + DAY);
    suggestion.info.explanation_url = Some(url.to_owned());
    suggestion
}

fn advice_of(suggestion: &RenewalSuggestion, previous: Option<&RenewalAdvice>, share: f64) -> RenewalAdvice {
    RenewalAdvice::of_suggestion(THUMBPRINT, suggestion, previous, START, &Jitter::fixed(share))
}

fn renew_at(advice: &RenewalAdvice) -> OffsetDateTime {
    advice.window.expect("a window").renew_at
}

fn planned_for(renew_at: OffsetDateTime) -> RenewalWindow {
    RenewalWindow { start: renew_at, end: renew_at + HOUR, renew_at }
}

#[test]
fn the_renewal_time_is_drawn_inside_the_suggested_window() {
    let window = suggestion(START + 10 * DAY, START + 20 * DAY);
    for (share, days) in [(0.0, 10.0), (0.5, 15.0), (0.999, 19.99)] {
        let drawn = renew_at(&advice_of(&window, None, share));
        let expected = START + DAY.mul_f64(days);
        assert!((drawn - expected).abs() < time::Duration::seconds(1), "{share}: {drawn}");
    }
}

#[test]
fn the_same_window_keeps_the_drawn_time_and_another_window_draws_again() {
    let (start, end) = (START + 10 * DAY, START + 20 * DAY);
    let first = advice_of(&suggestion(start, end), None, 0.25);
    for (moved, is_kept) in [
        (suggestion(start, end), true),
        (suggestion(start + 5 * MINUTE, end - 5 * MINUTE), true),
        (suggestion(start + 5 * MINUTE + SECOND, end), false),
        (suggestion(start, end + 5 * MINUTE + SECOND), false),
        (suggestion(start - 5 * DAY, end - 5 * DAY), false),
    ] {
        let again = advice_of(&moved, Some(&first), 0.75);
        assert_eq!(renew_at(&again) == renew_at(&first), is_kept, "{:?}", again.window);
    }

    let at_the_start = advice_of(&suggestion(start, end), None, 0.0);
    let later = advice_of(&suggestion(start + MINUTE, end), Some(&at_the_start), 0.5);
    assert!(renew_at(&later) >= start + MINUTE);
}

#[test]
fn the_next_question_follows_the_wait_the_ca_asked_for_within_bounds() {
    for (asked, expected) in [
        (None, 6 * HOUR),
        (Some(30 * SECOND), MINUTE),
        (Some(2 * HOUR), 2 * HOUR),
        (Some(10 * DAY), DAY),
        (Some(Duration::MAX), DAY),
    ] {
        let suggestion = RenewalSuggestion { ask_again_after: asked, ..suggestion(START, START + DAY) };
        let advice = advice_of(&suggestion, None, 0.5);
        assert_eq!((advice.checked_at, advice.next_check_at), (START, START + expected), "{asked:?}");
        assert_eq!((advice.error, advice.failures), (None, 0));
    }
}

#[test]
fn advice_is_outdated_at_its_next_check_and_when_that_is_more_than_a_day_away() {
    let advice = advice_of(&suggestion(START, START + DAY), None, 0.5);
    for (now, expected) in [
        (START, false),
        (START + 6 * HOUR - SECOND, false),
        (START + 6 * HOUR, true),
        (START - 18 * HOUR, false),
        (START - 18 * HOUR - SECOND, true),
    ] {
        assert_eq!(advice.is_outdated(now), expected, "{now}");
    }
}

#[test]
fn a_window_that_ends_before_it_starts_is_a_failure_that_keeps_the_earlier_window() {
    let good = advice_of(&suggestion(START + 10 * DAY, START + 20 * DAY), None, 0.5);
    for end in [START + DAY, START + 2 * DAY] {
        let wrong = suggestion(START + 2 * DAY, end);
        let advice = advice_of(&wrong, Some(&good), 0.5);
        assert_eq!(advice.window, good.window);
        assert_eq!(advice.error.as_deref(), Some("the CA's suggested window ends before it starts"));
        assert_eq!((advice.failures, advice.next_check_at), (1, START + 6 * HOUR));
        assert_eq!(advice_of(&wrong, None, 0.5).window, None);
    }
}

#[test]
fn after_a_lasting_error_the_ca_is_asked_again_in_six_hours() {
    let mut advice = advice_of(&explained("https://ca.example/why"), None, 0.5);
    let window = advice.window;
    for failures in 1..=3 {
        advice = RenewalAdvice::after_failure(THUMBPRINT, Some(&advice), START, &AcmeError::new("no such certificate"));
        assert_eq!((advice.failures, advice.next_check_at), (failures, START + 6 * HOUR));
        assert_eq!((advice.window, advice.error.as_deref()), (window, Some("no such certificate")));
        assert_eq!(advice.explanation_url.as_deref(), Some("https://ca.example/why"));
    }

    let recovered = advice_of(&suggestion(START, START + DAY), Some(&advice), 0.5);
    assert_eq!((recovered.failures, recovered.error), (0, None));
}

#[test]
fn after_temporary_errors_the_wait_doubles_up_to_six_hours() {
    let mut advice = None;
    for minutes in [5, 10, 20, 40, 80, 160, 320, 360, 360].into_iter().chain([360; 30]) {
        let next = RenewalAdvice::after_failure(THUMBPRINT, advice.as_ref(), START, &AcmeError::temporary("busy"));
        assert_eq!(next.next_check_at, START + minutes * MINUTE, "failure {}", next.failures);
        advice = Some(next);
    }
}

#[test]
fn a_wait_the_ca_asked_for_in_a_refusal_counts_when_it_is_longer() {
    for (error, asked, expected) in [
        (AcmeError::temporary("busy"), 20 * HOUR, 20 * HOUR),
        (AcmeError::temporary("busy"), MINUTE, 5 * MINUTE),
        (AcmeError::temporary("busy"), 10 * DAY, DAY),
        (AcmeError::new("refused"), 2 * HOUR, 6 * HOUR),
    ] {
        let error = AcmeError { retry_after: Some(asked), ..error };
        let advice = RenewalAdvice::after_failure(THUMBPRINT, None, START, &error);
        assert_eq!(advice.next_check_at, START + expected, "{error} {asked:?}");
    }
}

#[test]
fn a_ca_without_renewal_information_is_asked_again_tomorrow() {
    let advice = RenewalAdvice::without_renewal_info(THUMBPRINT, START);
    assert_eq!((advice.window, advice.error.clone(), advice.failures), (None, None, 0));
    assert_eq!(advice.next_check_at, START + DAY);
    assert!(!advice.is_outdated(START));
}

#[test]
fn text_from_the_ca_is_bounded_and_the_explanation_is_a_short_https_address() {
    let long = format!("https://ca.example/{}", "x".repeat(2048));
    for (url, expected) in [
        ("https://ca.example/why", Some("https://ca.example/why")),
        ("http://ca.example/why", None),
        ("javascript:alert(1)", None),
        ("not a url", None),
        (long.as_str(), None),
    ] {
        assert_eq!(advice_of(&explained(url), None, 0.5).explanation_url.as_deref(), expected, "{url}");
    }

    let error = AcmeError::new("é".repeat(5000));
    let advice = RenewalAdvice::after_failure(THUMBPRINT, None, START, &error);
    assert_eq!(advice.error.map(|text| text.chars().count()), Some(1024));
}

#[test]
fn a_certificate_is_due_when_the_drawn_time_comes_before_the_next_check() {
    let (not_before, not_after) = (START, START + 90 * DAY);
    let window = planned_for(START + 20 * DAY);
    for (now, expected) in [
        (START + 20 * DAY - HOUR - SECOND, false),
        (START + 20 * DAY - HOUR, true),
        (START + 40 * DAY, true),
    ] {
        assert_eq!(RULES.is_due(Some(&window), not_before, not_after, now), expected, "{now}");
    }

    let late = planned_for(START + 70 * DAY);
    assert!(!RULES.is_due(Some(&late), not_before, not_after, START + 65 * DAY));
}

#[test]
fn advice_alone_never_renews_a_young_certificate() {
    let past = planned_for(START - DAY);
    for (lifetime, youngest) in [(90 * DAY, 4 * DAY + 12 * HOUR), (6 * DAY, DAY), (20 * DAY, DAY)] {
        let not_after = START + lifetime;
        assert!(!RULES.is_due(Some(&past), START, not_after, START + youngest - SECOND), "{lifetime:?}");
        assert!(RULES.is_due(Some(&past), START, not_after, START + youngest), "{lifetime:?}");
    }
}

#[test]
fn a_wrong_window_cannot_let_a_certificate_expire() {
    let never = planned_for(START + 400 * DAY);
    let not_after = START + 90 * DAY;
    assert!(!RULES.is_due(Some(&never), START, not_after, START + 75 * DAY - SECOND));
    assert!(RULES.is_due(Some(&never), START, not_after, START + 75 * DAY + SECOND));

    let late_rules = RenewalRules { renew_at_remaining_share: 0.1, ..RULES };
    assert!(!late_rules.is_due(Some(&never), START, not_after, START + 81 * DAY - SECOND));
    assert!(late_rules.is_due(Some(&never), START, not_after, START + 81 * DAY + SECOND));
}

#[test]
fn without_a_window_the_remaining_lifetime_decides() {
    let not_after = START + 90 * DAY;
    for (now, expected) in [
        (START, false),
        (START + 60 * DAY - SECOND, false),
        (START + 60 * DAY + SECOND, true),
        (START + 91 * DAY, true),
    ] {
        assert_eq!(RULES.is_due(None, START, not_after, now), expected, "{now}");
    }
}

#[test]
fn advice_survives_json_and_belongs_to_one_certificate() {
    let advice = advice_of(&explained("https://ca.example/why"), None, 0.5);
    let failed = RenewalAdvice::after_failure(THUMBPRINT, Some(&advice), START, &AcmeError::temporary("busy"));
    for advice in [advice, failed, RenewalAdvice::without_renewal_info(THUMBPRINT, START)] {
        let json = serde_json::to_string(&advice).expect("JSON");
        assert_eq!(RenewalAdvice::parse(Some(&json), "AB12").as_ref(), Some(&advice), "{json}");
        assert_eq!(RenewalAdvice::parse(Some(&json), "cd34"), None);
    }

    for damaged in [None, Some(""), Some("not json"), Some("[]"), Some("{\"thumbprint\":\"ab12\"}")] {
        assert_eq!(RenewalAdvice::parse(damaged, THUMBPRINT), None, "{damaged:?}");
    }
}
