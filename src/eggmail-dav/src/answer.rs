use crate::DAV;
use crate::question::PropertyRequest;
use crate::xml::{Element, Name};

const FOUND: &str = "HTTP/1.1 200 OK";
const NOT_FOUND: &str = "HTTP/1.1 404 Not Found";
const FORBIDDEN: &str = "HTTP/1.1 403 Forbidden";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub address: String,
    pub is_missing: bool,
    pub found: Vec<Element>,
    pub unknown: Vec<Name>,
    pub refused: Vec<Name>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MultiStatus {
    pub entries: Vec<Entry>,
    pub sync_token: Option<String>,
}

impl Entry {
    pub fn missing(address: &str) -> Self {
        Self {
            address: address.to_owned(),
            is_missing: true,
            found: Vec::new(),
            unknown: Vec::new(),
            refused: Vec::new(),
        }
    }

    pub fn answering(address: &str, request: &PropertyRequest, properties: Vec<Element>, on_request: &[Name]) -> Self {
        let mut entry = Self { is_missing: false, ..Self::missing(address) };
        match request {
            PropertyRequest::All => {
                entry.found = properties.into_iter().filter(|property| !on_request.contains(&property.name)).collect();
            }
            PropertyRequest::Names => {
                entry.found = properties.into_iter().map(|property| Element::named(property.name)).collect();
            }
            PropertyRequest::Listed(names) => {
                for name in names {
                    match properties.iter().find(|property| property.name == *name) {
                        Some(property) => entry.found.push(property.clone()),
                        None => entry.unknown.push(name.clone()),
                    }
                }
            }
        }

        entry
    }

    fn to_element(&self) -> Element {
        let entry = Element::new(DAV, "response").with(Element::new(DAV, "href").with_text(self.address.as_str()));
        if self.is_missing {
            return entry.with(status(NOT_FOUND));
        }

        let named = |names: &[Name]| names.iter().cloned().map(Element::named).collect::<Vec<_>>();
        let groups = [
            (self.found.clone(), FOUND),
            (named(&self.unknown), NOT_FOUND),
            (named(&self.refused), FORBIDDEN),
        ];
        let is_empty = groups.iter().all(|(properties, _)| properties.is_empty());
        let shown = groups.into_iter().filter(|(properties, text)| {
            !properties.is_empty() || (is_empty && *text == FOUND)
        });
        entry.with_all(shown.map(|(properties, text)| {
            let properties = Element::new(DAV, "prop").with_all(properties);
            Element::new(DAV, "propstat").with(properties).with(status(text))
        }))
    }
}

impl MultiStatus {
    pub fn to_document(&self) -> String {
        let entries = self.entries.iter().map(Entry::to_element);
        let token = self.sync_token.as_ref().map(|token| Element::new(DAV, "sync-token").with_text(token.as_str()));
        Element::new(DAV, "multistatus").with_all(entries).with_all(token).to_document()
    }
}

pub fn failed_condition(namespace: &str, local: &str) -> String {
    Element::new(DAV, "error").with(Element::new(namespace, local)).to_document()
}

fn status(text: &str) -> Element {
    Element::new(DAV, "status").with_text(text)
}
