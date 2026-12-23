use std::collections::HashSet;

use super::{Obeyed, Session};
use crate::command::{KnownState, Selecting};
use crate::flags::{FlagSet, SystemFlags};
use crate::number_sets::{compact, contains};
use crate::response::Outcome;
use crate::selected::{SelectedFolder, uids_removed_before};
use crate::service::{Access, Folder, ImapMailbox, MailboxError, MessageState, UidSelection};

impl<M: ImapMailbox> Session<'_, M> {
    pub(super) async fn folder_named(&self, name: &str) -> Result<Folder, MailboxError> {
        let folders = self.mailbox.folders().await?;
        folders.into_iter().find(|folder| folder.name == name).ok_or(MailboxError::FolderNotFound)
    }

    pub(super) async fn select(&mut self, selecting: Selecting) -> Obeyed {
        if self.selected.take().is_some() && self.uses_quick_resync {
            self.connection.say("* OK [CLOSED] The previous folder is closed");
        }

        if selecting.known_state.is_some() && !self.uses_quick_resync {
            return Ok(Outcome::bad("QRESYNC is not enabled"));
        }

        self.uses_mod_sequences |= selecting.wants_mod_sequences;
        let folder = self.folder_named(&selecting.folder).await?;
        let states = self.mailbox.states(folder.id, &UidSelection::ALL, 0).await?;
        let is_read_only = selecting.is_read_only || self.access != Access::ReadWrite;
        self.describe(&folder, &states, is_read_only);
        let uids = states.iter().map(|state| state.uid).collect();
        self.selected = Some(SelectedFolder::new(&folder, is_read_only, uids));
        if let Some(known) = selecting.known_state.filter(|known| known.uid_validity == folder.uid_validity) {
            self.report_missed_changes(&folder, &known, &states).await?;
        }

        let code = if is_read_only { "READ-ONLY" } else { "READ-WRITE" };
        Ok(Outcome::ok("The folder is open").with_code(code))
    }

    fn describe(&mut self, folder: &Folder, states: &[MessageState], is_read_only: bool) {
        let mut flags = FlagSet { system: SystemFlags::ALL, keywords: Vec::new() };
        let mut known = HashSet::new();
        let keywords = states.iter().flat_map(|state| &state.flags.keywords);
        let new_keywords = keywords.filter(|keyword| known.insert(keyword.to_ascii_lowercase()));
        flags.keywords.extend(new_keywords.cloned());
        let output = self.connection.output();
        output.extend_from_slice(b"* FLAGS ");
        flags.append_to(output);
        output.extend_from_slice(b"\r\n* OK [PERMANENTFLAGS (");
        if !is_read_only {
            flags.append_names(output);
            output.extend_from_slice(b" \\*");
        }

        output.extend_from_slice(b")] These flags are kept\r\n");
        let first_unseen = states.iter().position(|state| !state.flags.system.contains(SystemFlags::SEEN));
        let mut lines = vec![format!("* {} EXISTS", states.len()), "* 0 RECENT".to_owned()];
        lines.extend(first_unseen.map(|position| format!("* OK [UNSEEN {}] The first unseen message", position + 1)));
        lines.push(format!("* OK [UIDVALIDITY {}] UIDs are valid", folder.uid_validity));
        lines.push(format!("* OK [UIDNEXT {}] The next UID", folder.uid_next));
        lines.push(format!("* OK [HIGHESTMODSEQ {}] The latest change", folder.mod_sequence));
        lines.iter().for_each(|line| self.connection.say(line));
    }

    async fn report_missed_changes(
        &mut self,
        folder: &Folder,
        known: &KnownState,
        states: &[MessageState],
    ) -> Obeyed<()> {
        let removed = self.mailbox.removed_uids(folder.id, known.mod_sequence).await?;
        let present: Vec<u32> = states.iter().map(|state| state.uid).collect();
        let vanished = uids_removed_before(known.uids.as_ref(), folder.uid_next, &present, removed);
        if !vanished.is_empty() {
            self.connection.say(&format!("* VANISHED (EARLIER) {}", compact(vanished)));
        }

        let known_uids = known.uids.as_ref().map(|uids| uids.resolve(folder.uid_next));
        for state in states.iter().filter(|state| state.mod_sequence > known.mod_sequence) {
            if known_uids.as_ref().is_none_or(|known| contains(known, state.uid)) {
                self.report_flags(state, true);
                self.connection.flush_when_large().await?;
            }
        }

        Ok(())
    }

    pub(super) async fn close_folder(&mut self) -> Obeyed {
        let selected = self.selected_folder()?;
        if !selected.is_read_only && self.access == Access::ReadWrite {
            self.delete_marked(None).await?;
        }

        self.unselect()
    }

    pub(super) fn unselect(&mut self) -> Obeyed {
        self.selected_folder()?;
        self.selected = None;
        Ok(Outcome::ok("The folder is closed"))
    }
}
