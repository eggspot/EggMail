use eggmail_storage::records::CollectionKind;

use super::{Place, address_of_item, path_in};

const OWNER: &str = "lan+work@example.com";

#[test]
fn an_address_leads_back_to_its_place() {
    let address = address_of_item(CollectionKind::Calendar, OWNER, "0199", "Họp 1.ics");
    let expected = Place::Item {
        kind: CollectionKind::Calendar,
        owner: OWNER.to_owned(),
        id: "0199".to_owned(),
        name: "Họp 1.ics".to_owned(),
    };

    assert!(address.is_ascii(), "{address}");
    assert_eq!(Place::of(&address), Some(expected.clone()));
    assert_eq!(Place::of(path_in(&format!("https://mail.example.com{address}"))), Some(expected));
}

#[test]
fn places_without_an_item_are_known_with_and_without_the_last_slash() {
    assert_eq!(Place::of("/dav"), Some(Place::Root));
    assert_eq!(Place::of("/dav/"), Some(Place::Root));
    let home = Some(Place::Home { kind: CollectionKind::Contacts, owner: "a@b.example".to_owned() });
    assert_eq!(Place::of("/dav/contacts/a%40b.example"), home);
    assert_eq!(Place::of("/dav/contacts/a@b.example/"), home);
}

#[test]
fn other_addresses_lead_nowhere() {
    for path in [
        "/davs",
        "/dav/other/a",
        "/dav/calendars",
        "/dav/calendars/a/b/c/d",
        "/dav/calendars/a/b/%2e%2e",
        "/dav/calendars/a/b/x%2Fy",
        "/dav/calendars/a/%ff",
    ] {
        assert_eq!(Place::of(path), None, "{path}");
    }
}
