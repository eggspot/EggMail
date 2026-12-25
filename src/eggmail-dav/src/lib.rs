//! Reads the questions and writes the answers of calendar and contact programs (WebDAV, RFC 4918 and RFC 6578;
//! CalDAV, RFC 4791; CardDAV, RFC 6352).

pub mod answer;
pub mod question;
pub mod xml;

use std::error::Error;
use std::fmt;

pub use self::answer::{Entry, MultiStatus};
pub use self::question::{PropertyChange, PropertyRequest, Report, TextFilter, TimeRange};
pub use self::xml::{Element, Name};

pub const DAV: &str = "DAV:";
pub const CALDAV: &str = "urn:ietf:params:xml:ns:caldav";
pub const CARDDAV: &str = "urn:ietf:params:xml:ns:carddav";
pub const CALENDAR_SERVER: &str = "http://calendarserver.org/ns/";
pub const APPLE_CALENDAR: &str = "http://apple.com/ns/ical/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DavError {
    Malformed,
    TooLarge,
    HasDocumentType,
    OtherQuestion,
    InvalidTime,
}

impl fmt::Display for DavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Malformed => "the request is no well-formed XML",
            Self::TooLarge => "the request holds too many parts",
            Self::HasDocumentType => "a document type is not allowed in a request",
            Self::OtherQuestion => "the request asks something else than the method says",
            Self::InvalidTime => "the request has a time that cannot be read",
        })
    }
}

impl Error for DavError {}
