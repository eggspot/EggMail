#[cfg(test)]
mod tests;

use eggmail_imap_server::{FlagSet, Folder, MessageDetails, MessageState, SpecialUse, SystemFlags, UidSelection};
use eggmail_mime::MessageStructure;
use eggmail_mime::structure::MessageEnvelope;
use eggmail_storage::records::{MailFlags, MailFolder, MailFolderRole, MailMessage, MailUidEntry, MailUids};
use uuid::Uuid;

const FORWARDED: &str = "$Forwarded";
const SYSTEM_FLAGS: [(MailFlags, SystemFlags); 5] = [
    (MailFlags::SEEN, SystemFlags::SEEN),
    (MailFlags::FLAGGED, SystemFlags::FLAGGED),
    (MailFlags::ANSWERED, SystemFlags::ANSWERED),
    (MailFlags::DRAFT, SystemFlags::DRAFT),
    (MailFlags::DELETED, SystemFlags::DELETED),
];

pub(super) fn number(value: i64) -> u32 {
    u32::try_from(value.max(0)).unwrap_or(u32::MAX)
}

pub(super) fn sequence(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

pub(super) fn stored_sequence(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub(super) fn stored_uids(uids: &UidSelection) -> MailUids {
    match uids {
        UidSelection::Range(range) => MailUids::Range(i64::from(*range.start())..=i64::from(*range.end())),
        UidSelection::Listed(uids) => MailUids::Listed(uids.iter().copied().map(i64::from).collect()),
    }
}

pub(super) fn folder_of(folder: MailFolder) -> Folder {
    Folder {
        id: folder.id,
        name: folder.name,
        special_use: match folder.role {
            MailFolderRole::None | MailFolderRole::Inbox | MailFolderRole::Snoozed | MailFolderRole::Scheduled => None,
            MailFolderRole::Drafts => Some(SpecialUse::Drafts),
            MailFolderRole::Sent => Some(SpecialUse::Sent),
            MailFolderRole::Archive => Some(SpecialUse::Archive),
            MailFolderRole::Spam => Some(SpecialUse::Junk),
            MailFolderRole::Trash => Some(SpecialUse::Trash),
        },
        uid_validity: number(folder.uid_validity),
        uid_next: number(folder.uid_next),
        message_count: number(folder.message_count),
        unseen_count: number(folder.unseen_count),
        is_subscribed: folder.is_subscribed,
        mod_sequence: sequence(folder.change_sequence),
    }
}

pub(super) fn flags_of(flags: MailFlags, keywords: &str) -> FlagSet {
    let mut system = SystemFlags::NONE;
    for (stored, shown) in SYSTEM_FLAGS {
        if flags.contains(stored) {
            system |= shown;
        }
    }

    let forwarded = flags.contains(MailFlags::FORWARDED).then(|| FORWARDED.to_owned());
    let keywords = keywords.split(' ').filter(|keyword| !keyword.is_empty()).map(str::to_owned);
    FlagSet { system, keywords: forwarded.into_iter().chain(keywords).collect() }
}

pub(super) fn stored_flags(system: SystemFlags, keywords: &[String]) -> (MailFlags, Vec<String>) {
    let mut flags = MailFlags::NONE;
    for (stored, shown) in SYSTEM_FLAGS {
        if system.contains(shown) {
            flags |= stored;
        }
    }

    let is_forwarded = |keyword: &String| keyword.eq_ignore_ascii_case(FORWARDED);
    if keywords.iter().any(is_forwarded) {
        flags |= MailFlags::FORWARDED;
    }

    (flags, keywords.iter().filter(|keyword| !is_forwarded(keyword)).map(|keyword| keyword.to_lowercase()).collect())
}

pub(super) fn state_of_entry(entry: &MailUidEntry) -> MessageState {
    state(entry.uid, entry.message_id, entry.change_sequence, flags_of(entry.flags, &entry.keywords))
}

pub(super) fn state_of_message(message: &MailMessage) -> MessageState {
    state(message.uid, message.id, message.change_sequence, flags_of(message.flags, &message.keywords))
}

fn state(uid: i64, id: Uuid, change_sequence: i64, flags: FlagSet) -> MessageState {
    MessageState { uid: number(uid), id, mod_sequence: sequence(change_sequence), flags }
}

pub(super) fn details_of(message: MailMessage) -> Result<MessageDetails, serde_json::Error> {
    let structure: MessageStructure = serde_json::from_str(&message.structure_json)?;
    Ok(MessageDetails {
        state: state_of_message(&message),
        received_at: message.received_at,
        sent_at: message.sent_at,
        size: sequence(message.size),
        envelope: MessageEnvelope {
            date: structure.date.clone(),
            subject: message.subject,
            addresses: serde_json::from_str(&message.addresses_json)?,
            in_reply_to: message.in_reply_to,
            message_id: message.message_id_header,
        },
        structure,
    })
}
