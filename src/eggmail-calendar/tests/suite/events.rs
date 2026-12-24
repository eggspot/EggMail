use eggmail_calendar::free_busy::busy_periods;
use eggmail_calendar::{Answer, CalendarError, CalendarObject, Event, EventTime, Frequency, Party, Recurrence};
use time::OffsetDateTime;
use time::macros::{date, datetime};

const NOW: OffsetDateTime = datetime!(2027-01-01 0:00 UTC);

fn berlin(at: time::PrimitiveDateTime) -> EventTime {
    EventTime::Local { at, zone: Some("Europe/Berlin".to_owned()) }
}

fn weekly_meeting() -> Event {
    let mut event =
        Event::new("one@example.com", berlin(datetime!(2027-03-22 9:00)), berlin(datetime!(2027-03-22 10:00)));
    event.summary = Some("Team; weekly, short".to_owned());
    event.recurrence = Some(Recurrence::every(Frequency::Weekly));
    event
}

fn starts(object: &CalendarObject, from: OffsetDateTime, to: OffsetDateTime) -> Vec<OffsetDateTime> {
    object.instances(from, to, 100).iter().map(|instance| instance.starts_at).collect()
}

#[test]
fn a_weekly_meeting_stays_at_its_hour_when_the_clocks_change() {
    let object = CalendarObject::of_event(&weekly_meeting(), NOW).unwrap();

    let found = starts(&object, datetime!(2027-03-20 0:00 UTC), datetime!(2027-04-06 0:00 UTC));

    let expected = [datetime!(2027-03-22 8:00 UTC), datetime!(2027-03-29 7:00 UTC), datetime!(2027-04-05 7:00 UTC)];
    assert_eq!(found, expected);
    assert!(object.to_text().contains("BEGIN:VTIMEZONE"));
}

#[test]
fn the_first_day_in_a_range_is_found_although_an_earlier_one_is_near() {
    let mut daily = weekly_meeting();
    daily.recurrence = Some(Recurrence::every(Frequency::Daily));
    daily.exceptions = vec![berlin(datetime!(2027-04-05 9:00))];
    let object = CalendarObject::of_event(&daily, NOW).unwrap();

    let found = object.instances(datetime!(2027-04-05 0:00 UTC), datetime!(2027-04-08 0:00 UTC), 1);

    let days: Vec<OffsetDateTime> = found.iter().map(|instance| instance.starts_at).collect();
    assert_eq!(days, [datetime!(2027-04-06 7:00 UTC)]);
}

#[test]
fn a_changed_and_a_removed_day_replace_their_repetitions() {
    let mut meeting = weekly_meeting();
    meeting.exceptions = vec![berlin(datetime!(2027-03-29 9:00))];
    let object = CalendarObject::of_event(&meeting, NOW).unwrap();
    let moved = Event {
        recurrence_id: Some(berlin(datetime!(2027-04-05 9:00))),
        start: berlin(datetime!(2027-04-06 11:00)),
        end: berlin(datetime!(2027-04-06 12:00)),
        recurrence: None,
        exceptions: Vec::new(),
        ..meeting
    };

    let object = object.replacing(&moved, NOW).unwrap();
    let object = CalendarObject::parse(&object.to_text()).unwrap();

    let found = starts(&object, datetime!(2027-03-20 0:00 UTC), datetime!(2027-04-13 0:00 UTC));
    let expected = [datetime!(2027-03-22 8:00 UTC), datetime!(2027-04-06 9:00 UTC), datetime!(2027-04-12 7:00 UTC)];
    assert_eq!(found, expected);
}

#[test]
fn a_whole_day_ends_when_the_next_begins() {
    let text = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART;VALUE=DATE:20270902\r\nSUMMARY:Quốc khánh\r\n\
        RRULE:FREQ=YEARLY\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

    let object = CalendarObject::parse(text).unwrap();

    assert_eq!(object.main().end, EventTime::Date(date!(2027 - 09 - 03)));
    let found = starts(&object, datetime!(2028-09-02 12:00 UTC), datetime!(2028-09-02 13:00 UTC));
    assert_eq!(found, [datetime!(2028-09-02 0:00 UTC)]);
    assert_eq!(object.span(), (datetime!(2027-09-02 0:00 UTC), None));
}

#[test]
fn what_this_program_does_not_know_is_kept_when_an_event_changes() {
    let text = "BEGIN:VCALENDAR\r\nPRODID:x\r\nX-WR-CALNAME:Own\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20270901T080000Z\r\n\
        DTEND:20270901T090000Z\r\nX-APPLE-TRAVEL:yes\r\nRRULE:FREQ=HOURLY\r\nBEGIN:VALARM\r\nTRIGGER:-PT15M\r\n\
        ACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let object = CalendarObject::parse(text).unwrap();
    let mut event = object.main().clone();
    assert_eq!((event.reminders.as_slice(), event.has_unknown_recurrence), ([15].as_slice(), true));

    event.summary = Some("New".to_owned());
    event.reminders = vec![5];
    let changed = object.replacing(&event, NOW).unwrap().to_text();

    for kept in ["X-WR-CALNAME:Own", "X-APPLE-TRAVEL:yes", "RRULE:FREQ=HOURLY", "TRIGGER:-PT5M", "SUMMARY:New"] {
        assert!(changed.contains(kept), "{kept}");
    }
    assert!(!changed.contains("PT15M"));
}

#[test]
fn people_are_read_and_written() {
    let mut event = weekly_meeting();
    event.organizer = Some(Party::new("lan@example.com", Some("Lan, Nguyễn")));
    event.attendees = vec![Party { answer: Answer::Tentative, ..Party::new("minh@example.net", None) }];

    let object = CalendarObject::parse(&CalendarObject::of_event(&event, NOW).unwrap().to_text()).unwrap();

    assert_eq!(object.main().organizer.as_ref().unwrap().name.as_deref(), Some("Lan, Nguyễn"));
    assert_eq!(object.main().attendees, event.attendees);
}

#[test]
fn busy_time_is_joined_and_free_events_do_not_count() {
    let event = |uid: &str, start, end| Event::new(uid, EventTime::Utc(start), EventTime::Utc(end));
    let mut free = event("free", datetime!(2027-01-04 12:00 UTC), datetime!(2027-01-04 13:00 UTC));
    free.is_free = true;
    let objects = [
        event("a", datetime!(2027-01-04 8:00 UTC), datetime!(2027-01-04 9:00 UTC)),
        event("b", datetime!(2027-01-04 8:30 UTC), datetime!(2027-01-04 10:00 UTC)),
        free,
    ]
    .map(|event| CalendarObject::of_event(&event, NOW).unwrap());

    let busy = busy_periods(&objects, datetime!(2027-01-04 8:15 UTC), datetime!(2027-01-05 0:00 UTC));

    assert_eq!(busy.len(), 1);
    assert_eq!((busy[0].starts_at, busy[0].ends_at), (datetime!(2027-01-04 8:15 UTC), datetime!(2027-01-04 10:00 UTC)));
}

#[test]
fn unusable_events_name_their_problem() {
    let event = |lines: &str| format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\n{lines}END:VEVENT\r\nEND:VCALENDAR\r\n");
    let cases = [
        (event("DTSTART:20270101\r\n"), CalendarError::MissingUid),
        (event("UID:a\r\n"), CalendarError::MissingStart),
        (event("UID:a\r\nDTSTART:20271301\r\n"), CalendarError::InvalidTime),
        (event("UID:a\r\nDTSTART;VALUE=DATE:99991231\r\n"), CalendarError::InvalidTime),
        ("BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n".to_owned(), CalendarError::NoEvent),
    ];
    for (text, error) in cases {
        assert_eq!(CalendarObject::parse(&text).unwrap_err(), error, "{text}");
    }
}

#[test]
fn the_last_day_of_the_calendar_is_no_problem() {
    let event =
        |lines: &str| format!("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\n{lines}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n");
    for lines in [
        "DTSTART:20270104T080000Z\r\nRRULE:FREQ=YEARLY;UNTIL=99991231",
        "DTSTART:99991231T235959Z\r\nRRULE:FREQ=DAILY",
        "DTSTART;VALUE=DATE:99991230",
        "DTSTART:00010101T000000Z\r\nDURATION:P1W",
    ] {
        let object = CalendarObject::parse(&event(lines)).unwrap();
        let from = datetime!(9999-12-31 0:00 UTC);
        assert!(object.instances(from, from + time::Duration::hours(23), 10).len() <= 1, "{lines}");
        object.span();
    }
}
