use super::*;

#[test]
fn time_spans_are_read_in_the_documented_form() {
    let cases = [
        ("00:00:30", Some(Duration::from_secs(30))),
        ("01:30", Some(Duration::from_mins(90))),
        ("2.00:00:00", Some(Duration::from_hours(48))),
        ("1.12:00:00.250", Some(Duration::from_millis(129_600_250))),
        ("00:00:00.0000001", Some(Duration::from_nanos(100))),
        ("5", Some(Duration::from_hours(120))),
        (" 00:01:00 ", Some(Duration::from_mins(1))),
        ("-00:00:01", None),
        ("24:00:00", None),
        ("00:60:00", None),
        ("00:00:60", None),
        ("1.5", None),
        ("soon", None),
        ("", None),
        ("99999999999999999999", None),
        ("18446744073709551615.00:00:00", None),
    ];
    for (text, expected) in cases {
        assert_eq!(Duration::parse(text), expected, "{text}");
    }
}

#[test]
fn a_time_span_is_written_in_the_form_it_is_read_in() {
    let cases = [
        (Duration::ZERO, "00:00:00"),
        (Duration::from_secs(3_723), "01:02:03"),
        (Duration::from_hours(49), "2.01:00:00"),
        (Duration::from_millis(1_500), "00:00:01.5000000"),
    ];
    for (duration, expected) in cases {
        assert_eq!(time_span_text(duration), expected);
        assert_eq!(Duration::parse(expected), Some(duration));
    }
}

#[test]
fn names_are_read_in_any_letter_case_and_numbers_only_in_range() {
    assert_eq!(bool::parse("True"), Some(true));
    assert_eq!(bool::parse("yes"), None);
    assert_eq!(ListenerMode::parse("starttls"), Some(ListenerMode::StartTls));
    assert_eq!(ListenerMode::parse("tls"), None);
    assert_eq!(u16::parse("65536"), None);
    assert_eq!(u32::parse("-1"), None);
    assert_eq!(u32::parse("1.5"), None);
    assert_eq!(f64::parse("NaN"), None);
    assert_eq!(f64::parse("0.25"), Some(0.25));
    assert_eq!(IpAddr::parse("[::1]"), "::1".parse().ok());
}
