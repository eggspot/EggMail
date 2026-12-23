use uuid::Uuid;

use super::{Interruption, Obeyed, Session};
use crate::command::{Appending, Copying, NumberSet, Numbering, StoreMode, Storing};
use crate::flags::{FlagSet, SystemFlags};
use crate::metrics;
use crate::number_sets::compact;
use crate::response::Outcome;
use crate::service::{
    CopiedMessage, FlagChange, Folder, ImapMailbox, MailboxError, MessageState, NewMessage, UidSelection,
};

const FLAGS_AT_ONCE: usize = 500;

fn change_of(storing: &Storing, state: &MessageState) -> FlagChange {
    let given = &storing.flags;
    let change = FlagChange { unchanged_since: storing.unchanged_since, ..FlagChange::default() };
    match storing.mode {
        StoreMode::Add => FlagChange { set: given.system, add_keywords: given.keywords.clone(), ..change },
        StoreMode::Remove => FlagChange { clear: given.system, remove_keywords: given.keywords.clone(), ..change },
        StoreMode::Replace => FlagChange {
            set: given.system,
            clear: SystemFlags::ALL.without(given.system),
            add_keywords: given.keywords.clone(),
            remove_keywords: keywords_to_drop(&state.flags, given),
            ..change
        },
    }
}

fn keywords_to_drop(existing: &FlagSet, wanted: &FlagSet) -> Vec<String> {
    existing.keywords.iter().filter(|keyword| !wanted.has_keyword(keyword)).cloned().collect()
}

impl<M: ImapMailbox> Session<'_, M> {
    pub(super) async fn store(&mut self, storing: &Storing) -> Obeyed {
        self.uses_mod_sequences |= storing.unchanged_since.is_some();
        let selected = self.changeable_folder()?;
        let folder = selected.id;
        let uids = self.uids_of(&storing.messages, storing.numbering)?;
        let selections = self.selected_folder()?.selections(&uids, FLAGS_AT_ONCE);
        let mut modified = Vec::new();
        let mut found = 0;
        for selection in selections {
            let states = self.mailbox.states(folder, &selection, 0).await?;
            found += states.len();
            for (change, states) in grouped_by_change(storing, &states) {
                let ids: Vec<Uuid> = states.iter().map(|state| state.id).collect();
                let outcome = self.mailbox.change_flags(&ids, &change).await?;
                if let Some(selected) = &mut self.selected {
                    selected.note_reported(&outcome.changed);
                }

                let missed = states.iter().filter(|state| outcome.modified_meanwhile.contains(&state.id));
                modified.extend(missed.map(|state| state.uid));
                if storing.is_silent {
                    self.report_mod_sequences(&outcome.changed);
                } else {
                    let with_uid = storing.numbering == Numbering::Uid || self.uses_quick_resync;
                    let unchanged = states.iter().copied().filter(|state| !outcome.concerns(state.id));
                    outcome.changed.iter().chain(unchanged).for_each(|state| self.report_flags(state, with_uid));
                }

                self.connection.flush_when_large().await?;
            }
        }

        if !modified.is_empty() {
            let numbers = self.numbers_of(modified, storing.numbering)?;
            let code = format!("MODIFIED {}", compact(numbers));
            return Ok(Outcome::ok("Some messages were changed by someone else").with_code(code));
        }

        if found < uids.len() && storing.numbering == Numbering::Sequence {
            return Ok(Outcome::no("Some of the messages no longer exist").with_code("EXPUNGEISSUED"));
        }

        Ok(Outcome::ok("The flags are stored"))
    }

    fn report_mod_sequences(&mut self, changed: &[MessageState]) {
        let Some(selected) = self.selected.as_ref().filter(|_| self.uses_mod_sequences) else {
            return;
        };
        for state in changed {
            if let Some(sequence) = selected.sequence_of(state.uid) {
                let MessageState { uid, mod_sequence, .. } = state;
                self.connection.say(&format!("* {sequence} FETCH (UID {uid} MODSEQ ({mod_sequence}))"));
            }
        }
    }

    fn numbers_of(&self, mut uids: Vec<u32>, numbering: Numbering) -> Obeyed<Vec<u32>> {
        uids.sort_unstable();
        if numbering == Numbering::Uid {
            return Ok(uids);
        }

        let selected = self.selected_folder()?;
        let numbers = uids.iter().filter_map(|uid| selected.sequence_of(*uid));
        Ok(numbers.filter_map(|number| u32::try_from(number).ok()).collect())
    }

    pub(super) fn uids_of(&self, set: &NumberSet, numbering: Numbering) -> Obeyed<Vec<u32>> {
        let uids = self.selected_folder()?.uids_of(set, numbering);
        uids.map_err(|_| Outcome::bad("There is no message with this number").into())
    }

    async fn states_of(&self, uids: &[u32]) -> Obeyed<Vec<MessageState>> {
        let selected = self.selected_folder()?;
        let mut states = Vec::with_capacity(uids.len());
        for selection in selected.selections(uids, UidSelection::MAX_LISTED) {
            states.extend(self.mailbox.states(selected.id, &selection, 0).await?);
        }

        Ok(states)
    }

    pub(super) async fn copy(&mut self, copying: &Copying) -> Obeyed {
        self.require_write_access()?;
        if copying.moves {
            self.changeable_folder()?;
        }

        let uids = self.uids_of(&copying.messages, copying.numbering)?;
        let target = self.target_folder(&copying.folder).await?;
        if copying.moves && self.selected_folder()?.id == target.id {
            return Ok(Outcome::no("The messages are in this folder already").with_code("CANNOT"));
        }

        let states = self.states_of(&uids).await?;
        let ids: Vec<Uuid> = states.iter().map(|state| state.id).collect();
        if ids.is_empty() {
            return Ok(Outcome::ok("There was nothing to do"));
        }

        if !copying.moves {
            let copied = self.mailbox.copy(&ids, target.id).await?;
            return Ok(with_new_uids(Outcome::ok("The messages are copied"), &target, &copied));
        }

        let moved = self.mailbox.move_to(&ids, target.id).await?;
        let outcome = with_new_uids(Outcome::ok("The messages are moved"), &target, &moved);
        self.connection.answer("*", &outcome);
        self.send_updates(true).await?;
        self.with_highest_mod_sequence(Outcome::ok("Done"))
    }

    async fn target_folder(&self, name: &str) -> Obeyed<Folder> {
        self.folder_named(name).await.map_err(|error| match error {
            MailboxError::FolderNotFound => {
                Interruption::Refused(Outcome::no(error.to_string()).with_code("TRYCREATE"))
            }
            error => error.into(),
        })
    }

    pub(super) async fn append(&mut self, appending: Appending) -> Obeyed {
        self.require_write_access()?;
        if appending.message.is_empty() {
            return Ok(Outcome::no("The message is empty").with_code("CANNOT"));
        }

        let folder = self.target_folder(&appending.folder).await?;
        let Appending { flags, received_at, message, .. } = appending;
        let uid = self.mailbox.append(folder.id, NewMessage { content: message, flags, received_at }).await?;
        metrics::APPENDED_MESSAGES.add(1);
        let code = format!("APPENDUID {} {uid}", folder.uid_validity);
        Ok(Outcome::ok("The message is stored").with_code(code))
    }

    pub(super) async fn expunge(&mut self, only: Option<&NumberSet>) -> Obeyed {
        self.changeable_folder()?;
        self.delete_marked(only).await?;
        self.send_updates(true).await?;
        self.with_highest_mod_sequence(Outcome::ok("The messages are deleted"))
    }

    pub(super) async fn delete_marked(&mut self, only: Option<&NumberSet>) -> Obeyed<()> {
        let selected = self.selected_folder()?;
        let states = match only {
            Some(only) => self.states_of(&selected.uids_of(only, Numbering::Uid).unwrap_or_default()).await?,
            None => self.mailbox.states(selected.id, &UidSelection::ALL, 0).await?,
        };
        let is_marked = |state: &&MessageState| state.flags.system.contains(SystemFlags::DELETED);
        let ids: Vec<Uuid> = states.iter().filter(is_marked).map(|state| state.id).collect();
        if !ids.is_empty() {
            self.mailbox.delete(&ids).await?;
        }

        Ok(())
    }

    fn with_highest_mod_sequence(&self, outcome: Outcome) -> Obeyed {
        if !self.uses_quick_resync {
            return Ok(outcome);
        }

        Ok(outcome.with_code(format!("HIGHESTMODSEQ {}", self.known_mod_sequence()?)))
    }
}

fn grouped_by_change<'s>(storing: &Storing, states: &'s [MessageState]) -> Vec<(FlagChange, Vec<&'s MessageState>)> {
    let mut groups: Vec<(FlagChange, Vec<&MessageState>)> = Vec::new();
    for state in states {
        let change = change_of(storing, state);
        match groups.iter_mut().find(|(known, _)| *known == change) {
            Some((_, states)) => states.push(state),
            None => groups.push((change, vec![state])),
        }
    }

    groups
}

fn with_new_uids(outcome: Outcome, target: &Folder, copied: &[CopiedMessage]) -> Outcome {
    if copied.is_empty() {
        return outcome;
    }

    let from = compact(copied.iter().map(|message| message.from_uid));
    let to = compact(copied.iter().map(|message| message.to_uid));
    outcome.with_code(format!("COPYUID {} {from} {to}", target.uid_validity))
}
