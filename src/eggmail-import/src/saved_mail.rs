#[cfg(test)]
mod tests;

use eggmail_mime::line_endings::{BareCr, to_crlf};
use eggmail_mime::{HeaderId, HeaderList, date};
use time::OffsetDateTime;

use crate::gmail_labels::GmailLabels;

const GMAIL_LABELS: &str = "X-Gmail-Labels";
const STATUS: &str = "Status";
const MORE_STATUS: &str = "X-Status";
const MOZILLA_STATUS: &str = "X-Mozilla-Status";
const NOTES_OF_THE_PROGRAM: [&str; 7] = [
    GMAIL_LABELS,
    "X-GM-THRID",
    STATUS,
    MORE_STATUS,
    MOZILLA_STATUS,
    "X-Mozilla-Status2",
    "X-Mozilla-Keys",
];
const LETTERS_OF_STATUS: &str = "RODNUAFT";

const MOZILLA_READ: u32 = 0x0001;
const MOZILLA_ANSWERED: u32 = 0x0002;
const MOZILLA_FLAGGED: u32 = 0x0004;
const MOZILLA_DELETED: u32 = 0x0008;
const MOZILLA_FORWARDED: u32 = 0x1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MailState {
    pub is_seen: bool,
    pub is_flagged: bool,
    pub is_answered: bool,
    pub is_forwarded: bool,
    pub is_draft: bool,
    pub is_deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedMail {
    pub raw: Vec<u8>,
    pub state: MailState,
    pub labels: Option<GmailLabels>,
    pub received_at: Option<OffsetDateTime>,
}

impl MailState {
    pub fn of_flags<S: AsRef<str>>(flags: &[S]) -> Self {
        let has = |name: &str| flags.iter().any(|flag| flag.as_ref().eq_ignore_ascii_case(name));
        Self {
            is_seen: has("\\Seen"),
            is_flagged: has("\\Flagged"),
            is_answered: has("\\Answered"),
            is_forwarded: has("$Forwarded"),
            is_draft: has("\\Draft"),
            is_deleted: has("\\Deleted"),
        }
    }

    fn of_mozilla(status: u32) -> Self {
        let has = |bit: u32| status & bit != 0;
        Self {
            is_seen: has(MOZILLA_READ),
            is_flagged: has(MOZILLA_FLAGGED),
            is_answered: has(MOZILLA_ANSWERED),
            is_forwarded: has(MOZILLA_FORWARDED),
            is_draft: false,
            is_deleted: has(MOZILLA_DELETED),
        }
    }

    fn of_letters(status: &str, more: &str) -> Self {
        Self {
            is_seen: status.contains('R'),
            is_flagged: more.contains('F'),
            is_answered: more.contains('A'),
            is_forwarded: false,
            is_draft: more.contains('T'),
            is_deleted: status.contains('D') || more.contains('D'),
        }
    }

    fn of_labels(labels: &GmailLabels) -> Self {
        Self { is_seen: !labels.is_unread, is_flagged: labels.is_starred, ..Self::default() }
    }

    fn of_old_mail() -> Self {
        Self { is_seen: true, ..Self::default() }
    }
}

impl SavedMail {
    pub fn read(content: &[u8]) -> Self {
        let raw = to_crlf(content, BareCr::ConvertToCrlf);
        let headers = HeaderList::parse(&raw);
        let labels = headers.first_named(GMAIL_LABELS).map(|header| GmailLabels::parse(&header.decoded_value()));
        Self {
            state: state_of(&headers, labels.as_ref()),
            received_at: received_at(&headers),
            raw: without_notes(&raw, &headers),
            labels,
        }
    }
}

pub fn received_at(headers: &HeaderList<'_>) -> Option<OffsetDateTime> {
    let received = headers.first_value(HeaderId::Received);
    let arrival = received.and_then(|received| date::parse(received.rsplit_once(';')?.1));
    arrival.or_else(|| date::parse(&headers.first_value(HeaderId::Date)?))
}

fn state_of(headers: &HeaderList<'_>, labels: Option<&GmailLabels>) -> MailState {
    if let Some(labels) = labels {
        return MailState::of_labels(labels);
    }

    let mozilla = headers.first_value_named(MOZILLA_STATUS);
    if let Some(status) = mozilla.and_then(|status| u32::from_str_radix(status.trim(), 16).ok()) {
        return MailState::of_mozilla(status);
    }

    match (letters_in(headers, STATUS), letters_in(headers, MORE_STATUS)) {
        (None, None) => MailState::of_old_mail(),
        (status, more) => MailState::of_letters(&status.unwrap_or_default(), &more.unwrap_or_default()),
    }
}

fn letters_in(headers: &HeaderList<'_>, name: &str) -> Option<String> {
    let value = headers.first_value_named(name)?.trim().to_owned();
    value.chars().all(|letter| LETTERS_OF_STATUS.contains(letter)).then_some(value)
}

fn without_notes(raw: &[u8], headers: &HeaderList<'_>) -> Vec<u8> {
    let mut kept = Vec::with_capacity(raw.len());
    let mut copied = 0;
    for note in headers.iter().filter(|header| NOTES_OF_THE_PROGRAM.iter().any(|name| header.name_is(name))) {
        kept.extend_from_slice(&raw[copied..note.offset()]);
        copied = note.end();
    }

    kept.extend_from_slice(&raw[copied..]);
    kept
}
