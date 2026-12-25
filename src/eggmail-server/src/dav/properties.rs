use std::sync::LazyLock;

use eggmail_dav::{APPLE_CALENDAR, CALDAV, CALENDAR_SERVER, CARDDAV, DAV, Element, Name};
use eggmail_storage::records::{CollectionItem, CollectionKind, VisibleCollection};

use super::place::{address_of_home, address_of_principal};
use super::type_of;
use crate::personal_collections::{COLORS, LONGEST_ITEM};

pub const SYNC_TOKEN_START: &str = "urn:eggmail:sync:";
const COLOR_VALUES: [(&str, [i32; 3]); 9] = [
    ("blue", [0x2f, 0x6f, 0xed]),
    ("green", [0x2e, 0x9e, 0x5b]),
    ("orange", [0xe8, 0x82, 0x1a]),
    ("purple", [0x8e, 0x4e, 0xc6]),
    ("red", [0xd9, 0x3a, 0x3a]),
    ("teal", [0x12, 0x9a, 0x9a]),
    ("pink", [0xd6, 0x40, 0x9f]),
    ("yellow", [0xd9, 0xa4, 0x06]),
    ("gray", [0x6b, 0x72, 0x80]),
];

pub static ON_REQUEST: LazyLock<Vec<Name>> =
    LazyLock::new(|| vec![Name::new(CALDAV, "calendar-data"), Name::new(CARDDAV, "address-data")]);

pub struct DirectoryBook {
    pub name: String,
    pub tag: String,
    pub cards: Vec<CollectionItem>,
}

pub fn tag_of(item: &CollectionItem) -> String {
    format!("\"{}\"", item.change_sequence)
}

pub fn color_near(written: &str) -> &'static str {
    let digits = written.trim().trim_start_matches('#');
    let part = |start: usize| digits.get(start..start + 2).and_then(|part| i32::from_str_radix(part, 16).ok());
    let (Some(red), Some(green), Some(blue)) = (part(0), part(2), part(4)) else {
        return COLORS[0];
    };
    let distance = |[own_red, own_green, own_blue]: [i32; 3]| {
        (own_red - red).pow(2) + (own_green - green).pow(2) + (own_blue - blue).pow(2)
    };
    COLOR_VALUES.iter().min_by_key(|(_, value)| distance(*value)).map_or(COLORS[0], |(name, _)| name)
}

fn color_value(name: &str) -> String {
    let [red, green, blue] =
        COLOR_VALUES.iter().find(|(known, _)| *known == name).map_or(COLOR_VALUES[0].1, |(_, value)| *value);
    format!("#{red:02X}{green:02X}{blue:02X}FF")
}

fn dav(local: &str) -> Element {
    Element::new(DAV, local)
}

fn address(local: &str, address: &str) -> Element {
    dav(local).with(dav("href").with_text(address))
}

fn common(owner: &str) -> Vec<Element> {
    let principal = address_of_principal(owner);
    vec![address("current-user-principal", &principal), address("owner", &principal)]
}

fn privileges(can_write: bool) -> Element {
    let names: &[&str] = if can_write { &["read", "write", "write-content", "bind", "unbind"] } else { &["read"] };
    let mut privileges: Vec<Element> = names.iter().map(|name| dav("privilege").with(dav(name))).collect();
    privileges.push(dav("privilege").with(dav("read-current-user-privilege-set")));
    dav("current-user-privilege-set").with_all(privileges)
}

pub fn properties_of_root(owner: &str) -> Vec<Element> {
    let mut properties = common(owner);
    properties.push(dav("resourcetype").with(dav("collection")));
    properties.push(dav("displayname").with_text("EggMail"));
    properties
}

pub fn properties_of_principal(owner: &str, name: &str) -> Vec<Element> {
    let principal = address_of_principal(owner);
    let home = |kind| dav("href").with_text(address_of_home(kind, owner));
    let mail_address = dav("href").with_text(format!("mailto:{owner}"));
    let mut properties = common(owner);
    properties.push(dav("resourcetype").with(dav("collection")).with(dav("principal")));
    properties.push(dav("displayname").with_text(name));
    properties.push(address("principal-URL", &principal));
    properties.push(Element::new(CALDAV, "calendar-home-set").with(home(CollectionKind::Calendar)));
    properties.push(Element::new(CARDDAV, "addressbook-home-set").with(home(CollectionKind::Contacts)));
    properties.push(
        Element::new(CALDAV, "calendar-user-address-set").with(mail_address).with(dav("href").with_text(principal)),
    );
    properties
}

pub fn properties_of_home(owner: &str) -> Vec<Element> {
    let mut properties = common(owner);
    properties.push(dav("resourcetype").with(dav("collection")));
    properties.push(privileges(true));
    properties
}

pub fn properties_of_collection(owner: &str, visible: &VisibleCollection) -> Vec<Element> {
    let (collection, can_write) = (&visible.collection, visible.access.may_write());
    let token = format!("{SYNC_TOKEN_START}{}:{}", collection.id.simple(), collection.change_sequence);
    let mut properties = common(owner);
    properties.push(dav("displayname").with_text(collection.name.as_str()));
    properties.push(privileges(can_write));
    properties.push(Element::new(CALENDAR_SERVER, "getctag").with_text(collection.change_sequence.to_string()));
    properties.push(dav("sync-token").with_text(token));
    match collection.kind {
        CollectionKind::Calendar => {
            let kind = dav("resourcetype").with(dav("collection")).with(Element::new(CALDAV, "calendar"));
            let events = Element::new(CALDAV, "comp").with_attribute("name", "VEVENT");
            let color = color_value(collection.color.as_deref().unwrap_or(COLORS[0]));
            properties.push(kind);
            properties.push(Element::new(CALDAV, "supported-calendar-component-set").with(events));
            properties.push(Element::new(CALDAV, "max-resource-size").with_text(LONGEST_ITEM.to_string()));
            properties.push(Element::new(APPLE_CALENDAR, "calendar-color").with_text(color));
            properties.push(reports(&[
                (CALDAV, "calendar-query"),
                (CALDAV, "calendar-multiget"),
                (CALDAV, "free-busy-query"),
                (DAV, "sync-collection"),
            ]));
        }
        CollectionKind::Contacts => properties.extend(properties_of_address_book(true)),
    }

    properties
}

pub fn properties_of_book(owner: &str, book: &DirectoryBook) -> Vec<Element> {
    let mut properties = common(owner);
    properties.push(dav("displayname").with_text(book.name.as_str()));
    properties.push(privileges(false));
    properties.push(Element::new(CALENDAR_SERVER, "getctag").with_text(book.tag.as_str()));
    properties.extend(properties_of_address_book(false));
    properties
}

fn properties_of_address_book(can_sync: bool) -> Vec<Element> {
    let known = |version: &str| {
        Element::new(CARDDAV, "address-data-type")
            .with_attribute("content-type", "text/vcard")
            .with_attribute("version", version)
    };
    let mut offered = vec![(CARDDAV, "addressbook-query"), (CARDDAV, "addressbook-multiget")];
    if can_sync {
        offered.push((DAV, "sync-collection"));
    }

    vec![
        dav("resourcetype").with(dav("collection")).with(Element::new(CARDDAV, "addressbook")),
        Element::new(CARDDAV, "supported-address-data").with(known("3.0")).with(known("4.0")),
        Element::new(CARDDAV, "max-resource-size").with_text(LONGEST_ITEM.to_string()),
        reports(&offered),
    ]
}

fn reports(names: &[(&str, &str)]) -> Element {
    let offered = names
        .iter()
        .map(|(namespace, local)| dav("supported-report").with(dav("report").with(Element::new(namespace, local))));
    dav("supported-report-set").with_all(offered)
}

pub fn properties_of_item(kind: CollectionKind, item: &CollectionItem) -> Vec<Element> {
    let content = match kind {
        CollectionKind::Calendar => Element::new(CALDAV, "calendar-data"),
        CollectionKind::Contacts => Element::new(CARDDAV, "address-data"),
    };
    vec![
        dav("resourcetype"),
        dav("getetag").with_text(tag_of(item)),
        dav("getcontenttype").with_text(type_of(kind)),
        dav("getcontentlength").with_text(item.content.len().to_string()),
        content.with_text(item.content.as_str()),
    ]
}

#[cfg(test)]
mod tests;
