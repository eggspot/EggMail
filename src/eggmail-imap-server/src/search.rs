#[cfg(test)]
mod tests;

use std::ops::RangeInclusive;

use eggmail_mime::encoded_words;
use eggmail_mime::{AddressEntry, HeaderList};
use time::{Date, OffsetDateTime, UtcOffset};

use crate::command::{Criterion, DateField, DateRelation};
use crate::number_sets::contains;
use crate::service::{MessageDetails, MessageState};

#[derive(Clone, Copy)]
pub(crate) struct Candidate<'m> {
    pub(crate) state: &'m MessageState,
    pub(crate) details: Option<&'m MessageDetails>,
    pub(crate) headers: Option<&'m HeaderList<'m>>,
}

#[derive(Debug, Default)]
pub(crate) struct FoundUids {
    pub(crate) by_words: Vec<(String, Vec<u32>)>,
    pub(crate) by_set: Vec<(Criterion, Vec<RangeInclusive<u32>>)>,
}

impl FoundUids {
    fn has_words(&self, words: &str, uid: u32) -> bool {
        self.by_words.iter().any(|(known, uids)| known == words && uids.binary_search(&uid).is_ok())
    }

    fn is_in_set(&self, criterion: &Criterion, uid: u32) -> bool {
        self.by_set.iter().any(|(known, ranges)| known == criterion && contains(ranges, uid))
    }
}

impl Criterion {
    pub(crate) fn parts(&self) -> impl Iterator<Item = &Self> {
        let mut waiting = vec![self];
        std::iter::from_fn(move || {
            let criterion = waiting.pop()?;
            match criterion {
                Self::Not(inner) => waiting.push(inner),
                Self::Either(first, second) => waiting.extend([&**second, &**first]),
                Self::All(all) => waiting.extend(all.iter().rev()),
                _ => {}
            }
            Some(criterion)
        })
    }

    pub(crate) fn matches(&self, message: Candidate<'_>, found: &FoundUids) -> Option<bool> {
        let state = message.state;
        match self {
            Self::Everything => Some(true),
            Self::Not(inner) => inner.matches(message, found).map(|matches| !matches),
            Self::Either(first, second) => match (first.matches(message, found), second.matches(message, found)) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
            Self::All(all) => {
                let mut is_certain = true;
                for criterion in all {
                    match criterion.matches(message, found) {
                        Some(false) => return Some(false),
                        Some(true) => {}
                        None => is_certain = false,
                    }
                }

                is_certain.then_some(true)
            }
            Self::Messages { .. } => Some(found.is_in_set(self, state.uid)),
            Self::Flag(flag) => Some(state.flags.system.contains(*flag)),
            Self::Keyword(keyword) => Some(state.flags.has_keyword(keyword)),
            Self::ModifiedSince(sequence) => Some(state.mod_sequence >= *sequence),
            Self::Words(words) => Some(found.has_words(words, state.uid)),
            Self::LargerThan(size) => message.details.map(|details| details.size > *size),
            Self::SmallerThan(size) => message.details.map(|details| details.size < *size),
            Self::Date { field, relation, date } => {
                message.details.map(|details| has_date(details, *field, *relation, *date))
            }
            Self::Header { name, text } => has_header(message, name, text),
        }
    }

    pub(crate) fn uses_mod_sequences(&self) -> bool {
        self.parts().any(|part| matches!(part, Self::ModifiedSince(_)))
    }
}

fn has_date(details: &MessageDetails, field: DateField, relation: DateRelation, wanted: Date) -> bool {
    let day = |at: OffsetDateTime| at.to_offset(UtcOffset::UTC).date();
    let date = match field {
        DateField::Received => Some(day(details.received_at)),
        DateField::Sent => details.sent_at.map(day),
    };
    date.is_some_and(|date| match relation {
        DateRelation::Before => date < wanted,
        DateRelation::On => date == wanted,
        DateRelation::Since => date >= wanted,
    })
}

fn has_header(message: Candidate<'_>, name: &str, text: &str) -> Option<bool> {
    let details = message.details?;
    let envelope = &details.envelope;
    let wanted = text.to_lowercase();
    let has_wanted = |value: &str| value.to_lowercase().contains(&wanted);
    let has_text = |value: &Option<String>| value.as_deref().is_some_and(has_wanted);
    let has_address = |entries: &[AddressEntry]| {
        entries.iter().any(|entry| entry.name.as_deref().is_some_and(has_wanted) || has_wanted(&entry.address))
    };
    let addresses = &envelope.addresses;
    Some(match name.to_ascii_uppercase().as_str() {
        "SUBJECT" => has_text(&envelope.subject),
        "MESSAGE-ID" => has_text(&envelope.message_id),
        "FROM" => has_address(&addresses.from),
        "TO" => has_address(&addresses.to),
        "CC" => has_address(&addresses.cc),
        "BCC" => has_address(&addresses.bcc),
        _ => message.headers?.iter().filter(|header| header.name_is(name)).any(|header| {
            let value = header.value();
            has_wanted(&value) || has_wanted(&encoded_words::decode(&value))
        }),
    })
}
