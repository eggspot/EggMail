use eggmail_calendar::{Card, CardEntry};

const APPLE: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:-//Apple Inc.//iOS 26//EN\r\nN:Nguyễn;Lan;;Ms.;\r\nFN:Lan Nguyễn\r\n\
    ORG:Example\\, Ltd;Sales\r\nitem1.EMAIL;type=INTERNET;type=pref:lan@example.com\r\nitem1.X-ABLabel:_$!<Other>!$_\r\n\
    EMAIL;type=INTERNET;type=WORK:lan@work.example\r\nTEL;type=CELL;type=VOICE:+84 90 000 0000\r\n\
    ADR;type=HOME:;;1 Lê Lợi;Huế;;;Việt Nam\r\nBDAY:1990-04-05\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAAA\r\nUID:one\r\nEND:VCARD\r\n";

fn entry(value: &str, kind: &str) -> CardEntry {
    CardEntry { value: value.to_owned(), kind: Some(kind.to_owned()) }
}

#[test]
fn a_card_of_a_phone_is_read() {
    let (card, _) = Card::parse(APPLE).unwrap();

    assert_eq!((card.uid.as_str(), card.full_name.as_str()), ("one", "Lan Nguyễn"));
    assert_eq!((card.given_name.as_deref(), card.family_name.as_deref()), (Some("Lan"), Some("Nguyễn")));
    assert_eq!(card.organization.as_deref(), Some("Example, Ltd, Sales"));
    assert_eq!(card.emails, [entry("lan@example.com", "other"), entry("lan@work.example", "work")]);
    assert_eq!(card.phones, [entry("+84 90 000 0000", "cell")]);
    assert_eq!(card.addresses, [entry("1 Lê Lợi\nHuế\nViệt Nam", "home")]);
    assert_eq!(card.birthday.as_deref(), Some("1990-04-05"));
    assert!(card.search_text().contains("lan@work.example"));
}

#[test]
fn a_change_keeps_the_photo_and_the_parts_that_did_not_change() {
    let (mut card, mut component) = Card::parse(APPLE).unwrap();
    card.title = Some("Buyer".to_owned());
    card.emails.truncate(1);

    card.write_to(&mut component);

    let written = component.to_text();
    let expected = ["PHOTO;ENCODING=b;TYPE=JPEG:AAAA", "TITLE:Buyer", "ORG:Example\\, Ltd;Sales", "N:Nguyễn;Lan;;Ms.;"];
    for kept in expected {
        assert!(written.contains(kept), "{kept}");
    }
    assert_eq!(
        Card::parse(&written).unwrap().0.emails,
        [CardEntry { value: "lan@example.com".to_owned(), kind: None }]
    );
}

#[test]
fn a_new_card_reads_back_the_same() {
    let card = Card {
        uid: "two".to_owned(),
        full_name: "Minh; Trần".to_owned(),
        emails: vec![entry("minh@example.net", "work")],
        phones: vec![entry("0900", "cell")],
        note: Some("Line one\nLine two".to_owned()),
        birthday: Some("--04-05".to_owned()),
        ..Card::default()
    };

    assert_eq!(Card::parse(&card.to_component().to_text()).unwrap().0, card);
}

#[test]
fn a_card_without_a_name_shows_what_it_has() {
    let card = |lines: &str| Card::parse(&format!("BEGIN:VCARD\r\nVERSION:4.0\r\n{lines}END:VCARD\r\n")).unwrap().0;

    assert_eq!(card("EMAIL:x@example.com\r\n").full_name, "x@example.com");
    assert_eq!(card("ORG:Example\r\n").full_name, "Example");
    assert_eq!(card("N:;Lan;;;\r\n").full_name, "Lan");
}
