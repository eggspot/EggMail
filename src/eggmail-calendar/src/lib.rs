//! Reads and writes calendar entries (iCalendar, RFC 5545, and invitations, RFC 5546) and contact cards (vCard,
//! RFC 6350 and RFC 2426), with their repetitions and time zones.

pub mod component;
pub mod content_line;
pub mod event;
pub mod event_time;
pub mod free_busy;
pub mod invitation;
pub mod recurrence;
pub mod text;
pub mod vcard;
pub mod zone;
mod zone_database;

use std::error::Error;
use std::fmt;

pub use self::component::Component;
pub use self::content_line::{ContentLine, Parameter};
pub use self::event::{Answer, CalendarObject, Event, EventStatus, Instance, Party};
pub use self::event_time::EventTime;
pub use self::recurrence::{Frequency, Recurrence};
pub use self::vcard::{Card, CardEntry};
pub use self::zone::Zone;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarError {
    TooLarge,
    TooDeep,
    MalformedLine,
    Unbalanced,
    Empty,
    NoEvent,
    MissingUid,
    MissingStart,
    InvalidTime,
    InvalidRecurrence,
}

impl fmt::Display for CalendarError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "it is larger than allowed",
            Self::TooDeep => "its parts lie too deep inside each other",
            Self::MalformedLine => "it has a line that is no property",
            Self::Unbalanced => "a part begins without an end",
            Self::Empty => "it holds nothing",
            Self::NoEvent => "it holds no event",
            Self::MissingUid => "the UID is missing",
            Self::MissingStart => "the start is missing",
            Self::InvalidTime => "it has a time that cannot be read",
            Self::InvalidRecurrence => "it has a repetition that cannot be read",
        })
    }
}

impl Error for CalendarError {}
