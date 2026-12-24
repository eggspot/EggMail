use eggmail_calendar::{Component, Zone};
use time::OffsetDateTime;
use time::macros::datetime;

fn hours_at(zone: &Zone, at: OffsetDateTime) -> f64 {
    f64::from(zone.offset_at(at.unix_timestamp())) / 3600.0
}

#[test]
fn zones_of_the_database_know_summer_time() {
    let cases = [
        ("Asia/Ho_Chi_Minh", 7.0, 7.0),
        ("Europe/Berlin", 1.0, 2.0),
        ("America/New_York", -5.0, -4.0),
        ("Australia/Sydney", 11.0, 10.0),
        ("Asia/Kolkata", 5.5, 5.5),
        ("UTC", 0.0, 0.0),
    ];
    for (name, january, july) in cases {
        let zone = Zone::named(name).expect(name);
        assert_eq!(hours_at(&zone, datetime!(2027-01-15 12:00 UTC)), january, "{name}");
        assert_eq!(hours_at(&zone, datetime!(2027-07-15 12:00 UTC)), july, "{name}");
        assert_eq!(hours_at(&zone, datetime!(2060-07-15 12:00 UTC)), july, "{name}");
    }

    assert!(Zone::named("Mars/Olympus").is_none());
}

#[test]
fn long_names_of_other_programs_lead_to_the_same_zone() {
    let zone = Zone::named("/mozilla.org/20050126_1/Europe/Berlin").unwrap();

    assert_eq!(zone.id(), "Europe/Berlin");
}

#[test]
fn a_written_zone_reads_back_with_the_same_times() {
    for name in ["Europe/Berlin", "America/New_York", "Asia/Ho_Chi_Minh", "Australia/Sydney", "Asia/Gaza"] {
        let zone = Zone::named(name).unwrap();
        let written = zone.to_component();
        let read = Zone::of_component(&Component::parse(&written.to_text(), "VTIMEZONE").unwrap()).unwrap();
        for day in 0..800 {
            let at = datetime!(2026-01-01 12:00 UTC) + time::Duration::days(day);
            assert_eq!(hours_at(&read, at), hours_at(&zone, at), "{name} {at}");
        }
    }
}

#[test]
fn a_time_that_does_not_exist_or_exists_twice_has_one_answer() {
    let zone = Zone::named("Europe/Berlin").unwrap();

    assert_eq!(zone.to_utc(datetime!(2027-03-28 2:30)), datetime!(2027-03-28 1:30 UTC));
    assert_eq!(zone.to_utc(datetime!(2027-10-31 2:30)), datetime!(2027-10-31 0:30 UTC));
    assert_eq!(zone.to_local(datetime!(2027-03-28 1:00 UTC)), datetime!(2027-03-28 3:00));
    assert_eq!(zone.to_local(datetime!(2027-03-28 0:59 UTC)), datetime!(2027-03-28 1:59));
}

#[test]
fn a_zone_of_outlook_is_read_from_its_own_rules() {
    let text = "BEGIN:VTIMEZONE\r\nTZID:W. Europe Standard Time\r\nBEGIN:STANDARD\r\nDTSTART:16010101T030000\r\n\
        TZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nRRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10\r\nEND:STANDARD\r\n\
        BEGIN:DAYLIGHT\r\nDTSTART:16010101T020000\r\nTZOFFSETFROM:+0100\r\nTZOFFSETTO:+0200\r\n\
        RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n";

    let zone = Zone::of_component(&Component::parse(text, "VTIMEZONE").unwrap()).unwrap();

    assert_eq!(hours_at(&zone, datetime!(2027-01-15 12:00 UTC)), 1.0);
    assert_eq!(hours_at(&zone, datetime!(2027-03-28 0:59 UTC)), 1.0);
    assert_eq!(hours_at(&zone, datetime!(2027-03-28 1:00 UTC)), 2.0);
}
