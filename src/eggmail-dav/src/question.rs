use eggmail_calendar::EventTime;
use time::OffsetDateTime;

use crate::xml::{Element, Name};
use crate::{CALDAV, CARDDAV, DAV, DavError};

const MOST_ADDRESSES: usize = 2_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PropertyRequest {
    All,
    Names,
    Listed(Vec<Name>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimeRange {
    pub from: Option<OffsetDateTime>,
    pub to: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFilter {
    pub property: String,
    pub text: Option<String>,
    pub is_missing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Report {
    CalendarQuery { properties: PropertyRequest, component: Option<String>, range: TimeRange },
    CalendarMultiget { properties: PropertyRequest, addresses: Vec<String> },
    ContactQuery { properties: PropertyRequest, filters: Vec<TextFilter>, needs_all: bool, limit: Option<usize> },
    ContactMultiget { properties: PropertyRequest, addresses: Vec<String> },
    Changes { properties: PropertyRequest, token: Option<String> },
    FreeBusy { range: TimeRange },
    Unknown(Name),
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PropertyChange {
    pub set: Vec<Element>,
    pub removed: Vec<Name>,
}

impl PropertyRequest {
    pub fn parse(body: &[u8]) -> Result<Self, DavError> {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self::All);
        }

        let root = Element::parse(body)?;
        if root.name.is(DAV, "propfind") { Ok(Self::inside(&root)) } else { Err(DavError::OtherQuestion) }
    }

    fn inside(element: &Element) -> Self {
        if element.child(DAV, "propname").is_some() {
            return Self::Names;
        }

        match element.child(DAV, "prop") {
            Some(properties) => Self::Listed(properties.children.iter().map(|child| child.name.clone()).collect()),
            None => Self::All,
        }
    }

    pub fn names_text_of(&self, namespace: &str, local: &str) -> bool {
        matches!(self, Self::Listed(names) if names.iter().any(|name| name.is(namespace, local)))
    }
}

impl TimeRange {
    fn of(element: Option<&Element>) -> Result<Self, DavError> {
        let read = |name: &str| match element.and_then(|element| element.attribute(name)) {
            None => Ok(None),
            Some(value) => match EventTime::parse(value, None) {
                Some(EventTime::Utc(at)) => Ok(Some(at)),
                Some(EventTime::Date(date)) => Ok(Some(date.midnight().assume_utc())),
                _ => Err(DavError::InvalidTime),
            },
        };
        Ok(Self { from: read("start")?, to: read("end")? })
    }

    pub fn is_open(&self) -> bool {
        self.from.is_none() && self.to.is_none()
    }
}

impl Report {
    pub fn parse(body: &[u8]) -> Result<Self, DavError> {
        let root = Element::parse(body)?;
        let properties = PropertyRequest::inside(&root);
        Ok(match (root.name.namespace.as_str(), root.name.local.as_str()) {
            (CALDAV, "calendar-query") => {
                let filter = root.child(CALDAV, "filter");
                let component = filter
                    .and_then(|filter| filter.child(CALDAV, "comp-filter"))
                    .and_then(|calendar| calendar.child(CALDAV, "comp-filter"))
                    .and_then(|component| component.attribute("name"))
                    .map(str::to_ascii_uppercase);
                let range = TimeRange::of(filter.and_then(|filter| filter.find(CALDAV, "time-range")))?;
                Self::CalendarQuery { properties, component, range }
            }
            (CALDAV, "calendar-multiget") => Self::CalendarMultiget { properties, addresses: addresses_in(&root) },
            (CALDAV, "free-busy-query") => {
                Self::FreeBusy { range: TimeRange::of(root.child(CALDAV, "time-range"))? }
            }
            (CARDDAV, "addressbook-query") => {
                let filter = root.child(CARDDAV, "filter");
                let limit = root.child(CARDDAV, "limit").and_then(|limit| limit.child(CARDDAV, "nresults"));
                Self::ContactQuery {
                    properties,
                    filters: filter.map(|filter| filters_in(filter)).unwrap_or_default(),
                    needs_all: filter.and_then(|filter| filter.attribute("test")) == Some("allof"),
                    limit: limit.and_then(|limit| limit.text.trim().parse().ok()),
                }
            }
            (CARDDAV, "addressbook-multiget") => Self::ContactMultiget { properties, addresses: addresses_in(&root) },
            (DAV, "sync-collection") => {
                let token = root.child(DAV, "sync-token").map(|token| token.text.trim().to_owned());
                Self::Changes { properties, token: token.filter(|token| !token.is_empty()) }
            }
            _ => Self::Unknown(root.name),
        })
    }
}

impl PropertyChange {
    pub fn parse(body: &[u8]) -> Result<Self, DavError> {
        if body.iter().all(u8::is_ascii_whitespace) {
            return Ok(Self::default());
        }

        let root = Element::parse(body)?;
        let is_known = [(DAV, "propertyupdate"), (DAV, "mkcol"), (CALDAV, "mkcalendar")]
            .iter()
            .any(|(namespace, local)| root.name.is(namespace, local));
        if !is_known {
            return Err(DavError::OtherQuestion);
        }

        let mut change = Self::default();
        for part in &root.children {
            let properties = part.children.iter().filter(|child| child.name.is(DAV, "prop"));
            for property in properties.flat_map(|properties| &properties.children) {
                if part.name.is(DAV, "remove") {
                    change.removed.push(property.name.clone());
                } else if part.name.is(DAV, "set") {
                    change.set.push(property.clone());
                }
            }
        }

        Ok(change)
    }

    pub fn text_of(&self, namespace: &str, local: &str) -> Option<&str> {
        let property = self.set.iter().find(|property| property.name.is(namespace, local))?;
        Some(property.text.trim())
    }

    pub fn names(&self) -> impl Iterator<Item = &Name> {
        self.set.iter().map(|property| &property.name).chain(&self.removed)
    }
}

fn addresses_in(root: &Element) -> Vec<String> {
    let addresses = root.children.iter().filter(|child| child.name.is(DAV, "href"));
    addresses.take(MOST_ADDRESSES).map(|address| address.text.trim().to_owned()).collect()
}

fn filters_in(filter: &Element) -> Vec<TextFilter> {
    let filters = filter.children.iter().filter(|child| child.name.is(CARDDAV, "prop-filter"));
    let read = |filter: &Element| TextFilter {
        property: filter.attribute("name").unwrap_or_default().to_ascii_uppercase(),
        text: filter.child(CARDDAV, "text-match").map(|text| text.text.trim().to_lowercase()),
        is_missing: filter.child(CARDDAV, "is-not-defined").is_some(),
    };
    filters.map(read).collect()
}
