#[cfg(test)]
mod tests;

use std::collections::HashSet;

use eggmail_mime::modified_utf7::encode;

use crate::command::{Listing, StatusItem};
use crate::mailbox_name::{SEPARATOR, matches};
use crate::response::append_text;
use crate::service::{Folder, SpecialUse};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListedFolder<'f> {
    pub(crate) name: &'f str,
    pub(crate) folder: Option<&'f Folder>,
    attributes: Vec<&'static str>,
    has_wanted_below: bool,
}

pub(crate) fn listed<'f>(folders: &'f [Folder], listing: &Listing) -> Vec<ListedFolder<'f>> {
    let patterns: Vec<String> =
        listing.patterns.iter().map(|pattern| format!("{}{pattern}", listing.reference)).collect();
    let selects = listing.only_subscribed || listing.only_special_use;
    let is_wanted = |folder: &Folder| {
        (!listing.only_subscribed || folder.is_subscribed)
            && (!listing.only_special_use || folder.special_use.is_some())
    };
    let parents = parents_of(folders.iter());
    let wanted_parents = parents_of(folders.iter().filter(|folder| is_wanted(folder)));
    let mut found = Vec::new();
    for (name, folder) in with_missing_parents(folders) {
        if !patterns.iter().any(|pattern| matches(pattern, name)) {
            continue;
        }

        let is_itself_wanted = folder.is_none_or(|folder| is_wanted(folder)) && (folder.is_some() || !selects);
        let looks_below = listing.matches_below || (listing.is_lsub && patterns[0].ends_with('%'));
        let has_wanted_below = selects && looks_below && wanted_parents.contains(name);
        if !is_itself_wanted && !has_wanted_below {
            continue;
        }

        let mut attributes = Vec::new();
        if folder.is_none() || (listing.is_lsub && !is_itself_wanted) {
            attributes.extend(if listing.is_lsub { &["\\Noselect"][..] } else { &["\\NonExistent", "\\Noselect"][..] });
        }

        attributes.push(if parents.contains(name) { "\\HasChildren" } else { "\\HasNoChildren" });
        attributes.extend(folder.and_then(|folder| folder.special_use).map(attribute_of));
        if listing.shows_subscribed && folder.is_some_and(|folder| folder.is_subscribed) {
            attributes.push("\\Subscribed");
        }

        let has_wanted_below = has_wanted_below && !listing.is_lsub;
        found.push(ListedFolder { name, folder, attributes, has_wanted_below });
    }

    found
}

fn attribute_of(special_use: SpecialUse) -> &'static str {
    match special_use {
        SpecialUse::Drafts => "\\Drafts",
        SpecialUse::Sent => "\\Sent",
        SpecialUse::Archive => "\\Archive",
        SpecialUse::Junk => "\\Junk",
        SpecialUse::Trash => "\\Trash",
    }
}

fn parent_names(name: &str) -> impl Iterator<Item = &str> {
    name.match_indices(SEPARATOR).map(|(end, _)| &name[..end])
}

fn parents_of<'f>(folders: impl Iterator<Item = &'f Folder>) -> HashSet<&'f str> {
    folders.flat_map(|folder| parent_names(&folder.name)).collect()
}

fn with_missing_parents(folders: &[Folder]) -> Vec<(&str, Option<&Folder>)> {
    let mut known: HashSet<&str> = folders.iter().map(|folder| folder.name.as_str()).collect();
    let mut all = Vec::with_capacity(folders.len());
    for folder in folders {
        all.extend(parent_names(&folder.name).filter(|parent| known.insert(parent)).map(|parent| (parent, None)));
        all.push((folder.name.as_str(), Some(folder)));
    }

    all
}

pub(crate) fn append_listed(output: &mut Vec<u8>, listed: &ListedFolder<'_>, is_lsub: bool) {
    let command = if is_lsub { "LSUB" } else { "LIST" };
    output.extend_from_slice(format!("* {command} ({}) \"{SEPARATOR}\" ", listed.attributes.join(" ")).as_bytes());
    append_name(output, listed.name);
    if listed.has_wanted_below {
        output.extend_from_slice(b" (\"CHILDINFO\" (\"SUBSCRIBED\"))");
    }

    output.extend_from_slice(b"\r\n");
}

pub(crate) fn append_name(output: &mut Vec<u8>, name: &str) {
    append_text(output, &encode(name));
}

pub(crate) fn append_status(output: &mut Vec<u8>, folder: &Folder, items: &[StatusItem]) {
    output.extend_from_slice(b"* STATUS ");
    append_name(output, &folder.name);
    let values: Vec<String> = items
        .iter()
        .map(|item| match item {
            StatusItem::Messages => format!("MESSAGES {}", folder.message_count),
            StatusItem::Recent => "RECENT 0".to_owned(),
            StatusItem::UidNext => format!("UIDNEXT {}", folder.uid_next),
            StatusItem::UidValidity => format!("UIDVALIDITY {}", folder.uid_validity),
            StatusItem::Unseen => format!("UNSEEN {}", folder.unseen_count),
            StatusItem::HighestModSequence => format!("HIGHESTMODSEQ {}", folder.mod_sequence),
        })
        .collect();
    output.extend_from_slice(format!(" ({})\r\n", values.join(" ")).as_bytes());
}
