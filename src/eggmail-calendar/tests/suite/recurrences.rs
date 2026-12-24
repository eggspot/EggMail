use eggmail_calendar::{EventTime, Recurrence};
use time::PrimitiveDateTime;
use time::macros::datetime;

const FAR: PrimitiveDateTime = datetime!(2030-01-01 0:00);

fn days_of(rule: &str, start: PrimitiveDateTime, most: usize) -> Vec<String> {
    let rule = Recurrence::parse(rule).expect("a rule");
    let last = rule.until.as_ref().map_or(FAR, EventTime::local);
    let written = |at: PrimitiveDateTime| format!("{:02}-{:02}", u8::from(at.month()), at.day());
    rule.occurrences(start, Some(last)).take(most).map(written).collect()
}

#[test]
fn the_examples_of_rfc_5545_give_its_dates() {
    let start = datetime!(1997-09-02 9:00);
    let cases: [(&str, PrimitiveDateTime, &str); 14] = [
        ("FREQ=DAILY;COUNT=4", start, "09-02 09-03 09-04 09-05"),
        ("FREQ=DAILY;INTERVAL=10;COUNT=5", start, "09-02 09-12 09-22 10-02 10-12"),
        (
            "FREQ=WEEKLY;UNTIL=19971007T000000Z;WKST=SU;BYDAY=TU,TH",
            start,
            "09-02 09-04 09-09 09-11 09-16 09-18 09-23 09-25 09-30 10-02",
        ),
        (
            "FREQ=WEEKLY;INTERVAL=2;WKST=SU;COUNT=8;BYDAY=TU,TH",
            start,
            "09-02 09-04 09-16 09-18 09-30 10-02 10-14 10-16",
        ),
        ("FREQ=MONTHLY;COUNT=4;BYDAY=1FR", datetime!(1997-09-05 9:00), "09-05 10-03 11-07 12-05"),
        (
            "FREQ=MONTHLY;INTERVAL=2;COUNT=6;BYDAY=1SU,-1SU",
            datetime!(1997-09-07 9:00),
            "09-07 09-28 11-02 11-30 01-04 01-25",
        ),
        ("FREQ=MONTHLY;COUNT=4;BYDAY=-2MO", datetime!(1997-09-22 9:00), "09-22 10-20 11-17 12-22"),
        ("FREQ=MONTHLY;BYMONTHDAY=-3;COUNT=4", datetime!(1997-09-28 9:00), "09-28 10-29 11-28 12-29"),
        ("FREQ=YEARLY;COUNT=4;BYMONTH=6,7", datetime!(1997-06-10 9:00), "06-10 07-10 06-10 07-10"),
        ("FREQ=YEARLY;INTERVAL=3;COUNT=4;BYYEARDAY=1,100,200", datetime!(1997-01-01 9:00), "01-01 04-10 07-19 01-01"),
        ("FREQ=YEARLY;BYDAY=20MO;COUNT=3", datetime!(1997-05-19 9:00), "05-19 05-18 05-17"),
        ("FREQ=YEARLY;BYWEEKNO=20;BYDAY=MO;COUNT=3", datetime!(1997-05-12 9:00), "05-12 05-11 05-17"),
        ("FREQ=MONTHLY;COUNT=3;BYDAY=TU,WE,TH;BYSETPOS=3", datetime!(1997-09-04 9:00), "09-04 10-07 11-06"),
        ("FREQ=MONTHLY;BYDAY=FR;BYMONTHDAY=13;COUNT=3", datetime!(1998-02-13 9:00), "02-13 03-13 11-13"),
    ];
    for (rule, start, expected) in cases {
        assert_eq!(days_of(rule, start, 20).join(" "), expected, "{rule}");
    }
}

#[test]
fn a_day_that_a_month_lacks_is_left_out() {
    let start = datetime!(2027-01-31 9:00);

    assert_eq!(days_of("FREQ=MONTHLY;COUNT=4", start, 9), ["01-31", "03-31", "05-31", "07-31"]);
}

#[test]
fn a_rule_that_never_matches_again_ends() {
    let start = datetime!(2027-01-01 9:00);

    assert_eq!(days_of("FREQ=YEARLY;BYMONTH=2;BYMONTHDAY=30", start, 5), ["01-01"]);
}

#[test]
fn a_rule_is_written_as_it_was_read() {
    for rule in [
        "FREQ=WEEKLY;INTERVAL=2;COUNT=8;BYDAY=TU,TH;WKST=SU",
        "FREQ=MONTHLY;UNTIL=20271224T000000Z;BYDAY=-1FR",
        "FREQ=YEARLY;BYMONTH=6;BYMONTHDAY=10",
    ] {
        assert_eq!(Recurrence::parse(rule).unwrap().to_text(), rule);
    }
}

#[test]
fn unusable_rules_are_refused() {
    for rule in ["", "COUNT=3", "FREQ=HOURLY", "FREQ=DAILY;INTERVAL=0", "FREQ=DAILY;BYMONTH=13", "FREQ=DAILY;BYDAY=XX"]
    {
        assert!(Recurrence::parse(rule).is_err(), "{rule}");
    }
}
