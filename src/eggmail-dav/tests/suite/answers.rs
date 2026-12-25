use eggmail_dav::{CALDAV, DAV, Element, Entry, MultiStatus, Name, PropertyRequest};

#[test]
fn an_answer_names_what_was_found_and_what_is_unknown() {
    let asked = vec![Name::new(DAV, "displayname"), Name::new("http://other.example/", "color")];
    let properties = vec![
        Element::new(DAV, "displayname").with_text("Lan & <co>"),
        Element::new(CALDAV, "calendar-data").with_text("BEGIN:VCALENDAR"),
    ];
    let entry = Entry::answering("/dav/a/", &PropertyRequest::Listed(asked), properties, &[]);
    let answer = MultiStatus { entries: vec![entry, Entry::missing("/dav/b")], sync_token: Some("urn:x:1".to_owned()) };

    let document = answer.to_document();

    for part in [
        "<d:href>/dav/a/</d:href>",
        "<d:displayname>Lan &amp; &lt;co&gt;</d:displayname>",
        "<color xmlns=\"http://other.example/\"/></d:prop><d:status>HTTP/1.1 404 Not Found</d:status>",
        "<d:response><d:href>/dav/b</d:href><d:status>HTTP/1.1 404 Not Found</d:status></d:response>",
        "<d:sync-token>urn:x:1</d:sync-token>",
    ] {
        assert!(document.contains(part), "{part} in {document}");
    }
    assert!(!document.contains("calendar-data"));
    assert!(Element::parse(document.as_bytes()).is_ok());
}

#[test]
fn everything_leaves_out_what_is_only_sent_on_request() {
    let data = Name::new(CALDAV, "calendar-data");
    let properties = || vec![Element::new(DAV, "getetag").with_text("\"1\""), Element::named(data.clone())];

    let all = Entry::answering("/a", &PropertyRequest::All, properties(), std::slice::from_ref(&data));
    let names = Entry::answering("/a", &PropertyRequest::Names, properties(), std::slice::from_ref(&data));

    assert_eq!((all.found.len(), names.found.len()), (1, 2));
    assert!(names.found.iter().all(|property| property.text.is_empty()));
}
