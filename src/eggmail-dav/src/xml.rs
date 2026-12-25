use std::collections::BTreeMap;

use quick_xml::NsReader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::ResolveResult;

use crate::{APPLE_CALENDAR, CALDAV, CALENDAR_SERVER, CARDDAV, DAV, DavError};

pub const LONGEST_BODY: usize = 2 * 1024 * 1024;
const MOST_ELEMENTS: usize = 20_000;
const DEEPEST: usize = 32;
const PREFIXES: [(&str, &str); 5] =
    [(DAV, "d"), (CALDAV, "cal"), (CARDDAV, "card"), (CALENDAR_SERVER, "cs"), (APPLE_CALENDAR, "ical")];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name {
    pub namespace: String,
    pub local: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Element {
    pub name: Name,
    pub attributes: BTreeMap<String, String>,
    pub children: Vec<Self>,
    pub text: String,
}

impl Name {
    pub fn new(namespace: &str, local: &str) -> Self {
        Self { namespace: namespace.to_owned(), local: local.to_owned() }
    }

    pub fn is(&self, namespace: &str, local: &str) -> bool {
        self.namespace == namespace && self.local == local
    }
}

impl Element {
    pub fn new(namespace: &str, local: &str) -> Self {
        Self::named(Name::new(namespace, local))
    }

    pub fn named(name: Name) -> Self {
        Self { name, attributes: BTreeMap::new(), children: Vec::new(), text: String::new() }
    }

    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }

    #[must_use]
    pub fn with(mut self, child: Self) -> Self {
        self.children.push(child);
        self
    }

    #[must_use]
    pub fn with_all(mut self, children: impl IntoIterator<Item = Self>) -> Self {
        self.children.extend(children);
        self
    }

    #[must_use]
    pub fn with_attribute(mut self, name: &str, value: &str) -> Self {
        self.attributes.insert(name.to_owned(), value.to_owned());
        self
    }

    pub fn child(&self, namespace: &str, local: &str) -> Option<&Self> {
        self.children.iter().find(|child| child.name.is(namespace, local))
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(String::as_str)
    }

    pub fn find(&self, namespace: &str, local: &str) -> Option<&Self> {
        if self.name.is(namespace, local) {
            return Some(self);
        }

        self.children.iter().find_map(|child| child.find(namespace, local))
    }

    pub fn parse(body: &[u8]) -> Result<Self, DavError> {
        if body.len() > LONGEST_BODY {
            return Err(DavError::TooLarge);
        }

        let body = std::str::from_utf8(body).map_err(|_| DavError::Malformed)?;
        let mut reader = NsReader::from_str(body.trim_start_matches('\u{feff}'));
        let mut open: Vec<Self> = Vec::new();
        let mut root = None;
        let mut count = 0;
        loop {
            let (namespace, event) = reader.read_resolved_event().map_err(|_| DavError::Malformed)?;
            match event {
                Event::Start(start) => {
                    let element = element_of(&namespace, &start)?;
                    count += 1;
                    if count > MOST_ELEMENTS || open.len() >= DEEPEST {
                        return Err(DavError::TooLarge);
                    }

                    open.push(element);
                }
                Event::Empty(start) => {
                    count += 1;
                    if count > MOST_ELEMENTS {
                        return Err(DavError::TooLarge);
                    }

                    close(element_of(&namespace, &start)?, &mut open, &mut root)?;
                }
                Event::End(_) => {
                    let ended = open.pop().ok_or(DavError::Malformed)?;
                    close(ended, &mut open, &mut root)?;
                }
                Event::Text(text) => append(&mut open, &text.xml10_content()),
                Event::CData(text) => append(&mut open, &text.xml10_content()),
                Event::GeneralRef(reference) => append(&mut open, &resolved(&reference)?),
                Event::DocType(_) => return Err(DavError::HasDocumentType),
                Event::Eof => break,
                Event::Comment(_) | Event::Decl(_) | Event::PI(_) => {}
            }
        }

        root.filter(|_| open.is_empty()).ok_or(DavError::Malformed)
    }

    pub fn to_document(&self) -> String {
        let mut output = String::from("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        self.write(&mut output, true);
        output
    }

    fn write(&self, output: &mut String, is_root: bool) {
        let prefix =
            PREFIXES.iter().find(|(namespace, _)| *namespace == self.name.namespace).map(|(_, prefix)| *prefix);
        let name = match prefix {
            Some(prefix) => format!("{prefix}:{}", self.name.local),
            None => self.name.local.clone(),
        };
        output.push('<');
        output.push_str(&name);
        if is_root {
            for (namespace, prefix) in PREFIXES {
                output.push_str(&format!(" xmlns:{prefix}=\"{namespace}\""));
            }
        }

        if prefix.is_none() {
            output.push_str(&format!(" xmlns=\"{}\"", escaped(&self.name.namespace)));
        }

        for (name, value) in &self.attributes {
            output.push_str(&format!(" {name}=\"{}\"", escaped(value)));
        }

        if self.children.is_empty() && self.text.is_empty() {
            output.push_str("/>");
            return;
        }

        output.push('>');
        output.push_str(&escaped(&self.text));
        self.children.iter().for_each(|child| child.write(output, false));
        output.push_str(&format!("</{name}>"));
    }
}

fn element_of(namespace: &ResolveResult<'_>, start: &BytesStart<'_>) -> Result<Element, DavError> {
    let namespace = match namespace {
        ResolveResult::Bound(namespace) => namespace.as_ref().to_owned(),
        ResolveResult::Unbound => String::new(),
        ResolveResult::Unknown(_) => return Err(DavError::Malformed),
    };
    let mut element = Element::named(Name { namespace, local: local_name(start.local_name().as_ref())? });
    for attribute in start.attributes() {
        let attribute = attribute.map_err(|_| DavError::Malformed)?;
        let name = local_name(attribute.key.local_name().as_ref())?;
        if attribute.key.as_namespace_binding().is_some() || name == "xmlns" {
            continue;
        }

        let value = quick_xml::escape::unescape(&attribute.value).map_err(|_| DavError::Malformed)?;
        element.attributes.insert(name, value.into_owned());
    }

    Ok(element)
}

fn local_name(name: &str) -> Result<String, DavError> {
    let is_plain = |character: char| character.is_alphanumeric() || matches!(character, '-' | '_' | '.');
    if !name.is_empty() && name.chars().all(is_plain) { Ok(name.to_owned()) } else { Err(DavError::Malformed) }
}

fn close(ended: Element, open: &mut [Element], root: &mut Option<Element>) -> Result<(), DavError> {
    match open.last_mut() {
        Some(parent) => parent.children.push(ended),
        None if root.is_none() => *root = Some(ended),
        None => return Err(DavError::Malformed),
    }

    Ok(())
}

fn append(open: &mut [Element], text: &str) {
    if let Some(element) = open.last_mut() {
        element.text.push_str(text);
    }
}

fn resolved(reference: &BytesRef<'_>) -> Result<String, DavError> {
    if let Some(character) = reference.resolve_char_ref().map_err(|_| DavError::Malformed)? {
        return Ok(character.to_string());
    }

    resolve_predefined_entity(reference).map(str::to_owned).ok_or(DavError::Malformed)
}

fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\r' => escaped.push_str("&#13;"),
            '\n' | '\t' => escaped.push(character),
            character if character.is_control() || matches!(character, '\u{fffe}' | '\u{ffff}') => {}
            character => escaped.push(character),
        }
    }

    escaped
}
