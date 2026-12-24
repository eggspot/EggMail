use eggmail_calendar::invitation::{
    Method, cancelled, is_newer, merged, message_for, reply, with_answer, with_reply, without_cancelled,
};
use eggmail_calendar::{Answer, CalendarObject, Event, EventStatus, EventTime, Frequency, Party, Recurrence};
use time::OffsetDateTime;
use time::macros::datetime;

const NOW: OffsetDateTime = datetime!(2027-01-01 0:00 UTC);
const LAN: &str = "lan@example.com";
const MINH: &str = "minh@example.net";

fn meeting() -> CalendarObject {
    let start = EventTime::Utc(datetime!(2027-02-01 8:00 UTC));
    let mut event = Event::new("one@example.com", start, EventTime::Utc(datetime!(2027-02-01 9:00 UTC)));
    event.organizer = Some(Party::new(LAN, Some("Lan")));
    event.attendees = vec![Party::new(LAN, None), Party::new(MINH, Some("Minh"))];
    event.recurrence = Some(Recurrence::every(Frequency::Daily));
    event.reminders = vec![10];
    CalendarObject::of_event(&event, NOW).expect("an event")
}

fn answer_of(object: &CalendarObject, address: &str) -> Answer {
    object.main().attendees.iter().find(|attendee| attendee.is(address)).expect("an attendee").answer
}

#[test]
fn a_reply_reaches_the_copy_of_the_organizer() {
    let invitation = CalendarObject::of_component(message_for(&meeting(), Method::Request)).unwrap();
    assert_eq!(Method::of(&invitation), Method::Request);
    assert!(!invitation.to_text().contains("VALARM"));

    let reply = reply(&invitation, &invitation.main().attendees[1], Answer::Accepted, NOW).unwrap();
    let reply = CalendarObject::parse(&reply.to_text()).unwrap();
    assert_eq!((Method::of(&reply), reply.main().attendees.len()), (Method::Reply, 1));

    let updated = with_reply(&meeting(), &reply, NOW).unwrap().unwrap();
    assert_eq!((answer_of(&updated, MINH), answer_of(&updated, LAN)), (Answer::Accepted, Answer::Waiting));
}

#[test]
fn a_reply_about_one_day_changes_that_day_only() {
    let day = EventTime::Utc(datetime!(2027-02-03 8:00 UTC));
    let only_that_day = Event {
        recurrence_id: Some(day.clone()),
        start: day.clone(),
        end: EventTime::Utc(datetime!(2027-02-03 9:00 UTC)),
        recurrence: None,
        attendees: vec![Party { answer: Answer::Declined, ..Party::new(MINH, None) }],
        ..meeting().main().clone()
    };
    let reply = CalendarObject::of_event(&only_that_day, NOW).unwrap();

    let updated = with_reply(&meeting(), &reply, NOW).unwrap().unwrap();

    assert_eq!(answer_of(&updated, MINH), Answer::Waiting);
    assert_eq!(updated.override_of(&day).unwrap().attendees[1].answer, Answer::Declined);
}

#[test]
fn replies_of_strangers_and_about_other_events_change_nothing() {
    assert_eq!(with_answer(&meeting(), "other@example.org", Answer::Accepted, NOW).unwrap(), None);

    let mut other = meeting().main().clone();
    other.uid = "two@example.com".to_owned();
    let other = CalendarObject::of_event(&other, NOW).unwrap();
    assert_eq!(with_reply(&meeting(), &other, NOW).unwrap(), None);
}

#[test]
fn a_cancelled_day_leaves_the_others() {
    let day = EventTime::Utc(datetime!(2027-02-03 8:00 UTC));
    let cancel = Event { recurrence_id: Some(day.clone()), start: day, recurrence: None, ..meeting().main().clone() };
    let cancel = CalendarObject::of_event(&cancel, NOW).unwrap();

    let left = without_cancelled(&meeting(), &cancel, NOW).unwrap().unwrap();

    let found = left.instances(datetime!(2027-02-02 0:00 UTC), datetime!(2027-02-05 0:00 UTC), 10);
    assert_eq!(found.len(), 2);
    assert_eq!(without_cancelled(&meeting(), &meeting(), NOW).unwrap(), None);
    assert_eq!(without_cancelled(&cancel, &cancel, NOW).unwrap(), None, "nothing is left of the only day");
}

#[test]
fn an_answer_does_not_make_the_invitation_look_old() {
    let invitation = meeting();
    let later = NOW + time::Duration::hours(1);

    let answered = with_answer(&invitation, MINH, Answer::Accepted, later).unwrap().unwrap();

    assert!(is_newer(&invitation, &answered));
}

#[test]
fn an_update_counts_only_when_it_is_newer() {
    let known = meeting();
    let update = cancelled(&known, NOW).unwrap();

    assert!(is_newer(&update, &known) && !is_newer(&known, &update));
    assert_eq!(update.main().status, EventStatus::Cancelled);
    assert_eq!(merged(&known, &update, NOW).unwrap().main().sequence, 1);
}
