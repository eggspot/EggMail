use eggmail_storage::records::CollectionKind;
use percent_encoding::{percent_decode_str, utf8_percent_encode};

use crate::api::answers::PATH_SEGMENT;
use crate::personal_collections::is_item_name;

pub const COMPANY: &str = "company";
const START: &str = "/dav";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Root,
    Principal { owner: String },
    Home { kind: CollectionKind, owner: String },
    Collection { kind: CollectionKind, owner: String, id: String },
    Item { kind: CollectionKind, owner: String, id: String, name: String },
}

impl Place {
    pub fn of(path: &str) -> Option<Self> {
        let rest = path.strip_prefix(START)?;
        if !rest.is_empty() && !rest.starts_with('/') {
            return None;
        }

        let decode = |part: &str| percent_decode_str(part).decode_utf8().ok().map(|part| part.into_owned());
        let parts: Option<Vec<String>> = rest.split('/').filter(|part| !part.is_empty()).map(decode).collect();
        let mut parts = parts?.into_iter();
        let Some(section) = parts.next() else {
            return Some(Self::Root);
        };
        let kind = match section.as_str() {
            "principals" => {
                let owner = parts.next()?;
                return parts.next().is_none().then_some(Self::Principal { owner });
            }
            "calendars" => CollectionKind::Calendar,
            "contacts" => CollectionKind::Contacts,
            _ => return None,
        };
        let owner = parts.next()?;
        match (parts.next(), parts.next(), parts.next()) {
            (None, ..) => Some(Self::Home { kind, owner }),
            (Some(id), None, _) => Some(Self::Collection { kind, owner, id: id.to_lowercase() }),
            (Some(id), Some(name), None) if is_item_name(&name) => {
                Some(Self::Item { kind, owner, id: id.to_lowercase(), name })
            }
            _ => None,
        }
    }

    pub fn owner(&self) -> Option<&str> {
        match self {
            Self::Root => None,
            Self::Principal { owner }
            | Self::Home { owner, .. }
            | Self::Collection { owner, .. }
            | Self::Item { owner, .. } => Some(owner),
        }
    }
}

pub fn path_in(address: &str) -> &str {
    match address.split_once("://") {
        Some((_, rest)) => rest.find('/').map_or("/", |start| &rest[start..]),
        None => address,
    }
}

pub fn address_of_principal(owner: &str) -> String {
    format!("{START}/principals/{}/", encoded(owner))
}

pub fn address_of_home(kind: CollectionKind, owner: &str) -> String {
    let section = match kind {
        CollectionKind::Calendar => "calendars",
        CollectionKind::Contacts => "contacts",
    };
    format!("{START}/{section}/{}/", encoded(owner))
}

pub fn address_of_collection(kind: CollectionKind, owner: &str, id: &str) -> String {
    format!("{}{}/", address_of_home(kind, owner), encoded(id))
}

pub fn address_of_item(kind: CollectionKind, owner: &str, id: &str, name: &str) -> String {
    format!("{}{}", address_of_collection(kind, owner, id), encoded(name))
}

fn encoded(text: &str) -> String {
    utf8_percent_encode(text, PATH_SEGMENT).to_string()
}

#[cfg(test)]
mod tests;
