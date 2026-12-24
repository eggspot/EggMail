use eggmail_dav::{
    APPLE_CALENDAR, CALDAV, DAV, DavError, Name, PropertyChange, PropertyRequest, Report, TextFilter, TimeRange,
};
use time::macros::datetime;

#[test]
fn the_properties_a_program_asks_for_are_read() {
    let body = br#"<?xml version="1.0"?><propfind xmlns="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
        <prop><displayname/><C:calendar-home-set/></prop></propfind>"#;

    let expected = vec![Name::new(DAV, "displayname"), Name::new(CALDAV, "calendar-home-set")];
    assert_eq!(PropertyRequest::parse(body), Ok(PropertyRequest::Listed(expected)));
    assert_eq!(PropertyRequest::parse(b" \r\n"), Ok(PropertyRequest::All));
    let names = br#"<d:propfind xmlns:d="DAV:"><d:propname/></d:propfind>"#;
    assert_eq!(PropertyRequest::parse(names), Ok(PropertyRequest::Names));
}

#[test]
fn a_calendar_program_asks_for_the_events_of_a_time() {
    let body = br#"<C:calendar-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav">
        <D:prop><D:getetag/></D:prop><C:filter><C:comp-filter name="VCALENDAR"><C:comp-filter name="VEVENT">
        <C:time-range start="20270104T000000Z" end="20270105T000000Z"/></C:comp-filter></C:comp-filter></C:filter>
        </C:calendar-query>"#;

    let expected = Report::CalendarQuery {
        properties: PropertyRequest::Listed(vec![Name::new(DAV, "getetag")]),
        component: Some("VEVENT".to_owned()),
        range: TimeRange { from: Some(datetime!(2027-01-04 0:00 UTC)), to: Some(datetime!(2027-01-05 0:00 UTC)) },
    };
    assert_eq!(Report::parse(body), Ok(expected));
}

#[test]
fn a_contact_program_searches_and_syncs() {
    let query = br#"<C:addressbook-query xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:carddav"><D:prop/>
        <C:filter test="anyof"><C:prop-filter name="fn"><C:text-match match-type="contains">L&#97;n &amp; Co</C:text-match>
        </C:prop-filter></C:filter><C:limit><C:nresults>20</C:nresults></C:limit></C:addressbook-query>"#;
    let filter = TextFilter { property: "FN".to_owned(), text: Some("lan & co".to_owned()), is_missing: false };
    let expected = Report::ContactQuery {
        properties: PropertyRequest::Listed(Vec::new()),
        filters: vec![filter],
        needs_all: false,
        limit: Some(20),
    };
    assert_eq!(Report::parse(query), Ok(expected));

    let sync = br#"<sync-collection xmlns="DAV:"><sync-token>urn:x:5</sync-token><sync-level>1</sync-level>
        <prop><getetag/></prop></sync-collection>"#;
    let expected = Report::Changes {
        properties: PropertyRequest::Listed(vec![Name::new(DAV, "getetag")]),
        token: Some("urn:x:5".to_owned()),
    };
    assert_eq!(Report::parse(sync), Ok(expected));
}

#[test]
fn a_new_calendar_brings_its_name_and_color() {
    let body = br##"<C:mkcalendar xmlns:D="DAV:" xmlns:C="urn:ietf:params:xml:ns:caldav" xmlns:A="http://apple.com/ns/ical/">
        <D:set><D:prop><D:displayname>Work</D:displayname><A:calendar-color>#FF0000FF</A:calendar-color></D:prop></D:set>
        </C:mkcalendar>"##;

    let change = PropertyChange::parse(body).unwrap();

    assert_eq!(change.text_of(DAV, "displayname"), Some("Work"));
    assert_eq!(change.text_of(APPLE_CALENDAR, "calendar-color"), Some("#FF0000FF"));
}

#[test]
fn hostile_and_foreign_requests_are_refused() {
    let entity = br#"<!DOCTYPE a [<!ENTITY b "c">]><propfind xmlns="DAV:">&b;</propfind>"#;
    let deep = "<a xmlns=\"DAV:\">".repeat(100);
    let cases = [
        (entity.as_slice(), DavError::HasDocumentType),
        (deep.as_bytes(), DavError::TooLarge),
        (b"<propfind xmlns=\"DAV:\">", DavError::Malformed),
        (b"<x:propfind/>", DavError::Malformed),
        (b"<propfind xmlns=\"DAV:\">&unknown;</propfind>", DavError::Malformed),
        (b"<other xmlns=\"DAV:\"/>", DavError::OtherQuestion),
        (b"no xml", DavError::Malformed),
    ];
    for (body, error) in cases {
        assert_eq!(
            PropertyRequest::parse(body),
            Err(error),
            "{}",
            String::from_utf8_lossy(&body[..body.len().min(80)])
        );
    }
}
