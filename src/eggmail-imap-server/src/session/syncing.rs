use super::{Obeyed, Session};
use crate::connection::End;
use crate::number_sets::compact;
use crate::service::{ImapMailbox, MessageState, UidSelection};

impl<M: ImapMailbox> Session<'_, M> {
    pub(super) async fn send_updates(&mut self, with_removals: bool) -> Obeyed<()> {
        let Some(selected) = &mut self.selected else {
            return Ok(());
        };
        let folders = self.mailbox.folders().await?;
        let Some(latest) = folders.iter().find(|folder| folder.id == selected.id).map(|folder| folder.mod_sequence)
        else {
            return Err(End::Saying("The open folder no longer exists").into());
        };
        if with_removals && latest > selected.removals_known_to {
            let removed = match self.mailbox.removed_uids(selected.id, selected.removals_known_to).await? {
                Some(removed) => removed,
                None => {
                    let present = self.mailbox.states(selected.id, &UidSelection::ALL, 0).await?;
                    selected.uids_missing_in(&present)
                }
            };
            let removed = selected.remove(removed);
            selected.removals_known_to = latest;
            self.report_removed(&removed);
        }

        let Some(selected) = &mut self.selected else {
            return Ok(());
        };
        if latest > selected.changes_known_to {
            let states = self.mailbox.states(selected.id, &UidSelection::ALL, selected.changes_known_to).await?;
            let (has_new, changed) = selected.take_changes(states);
            selected.changes_known_to = latest;
            if has_new {
                let count = selected.message_count();
                self.connection.say(&format!("* {count} EXISTS"));
            }

            for state in &changed {
                self.report_flags(state, self.uses_quick_resync);
                self.connection.flush_when_large().await?;
            }
        }

        Ok(())
    }

    fn report_removed(&mut self, removed: &[(usize, u32)]) {
        if removed.is_empty() {
            return;
        }

        if self.uses_quick_resync {
            let uids = compact(removed.iter().rev().map(|(_, uid)| *uid));
            self.connection.say(&format!("* VANISHED {uids}"));
            return;
        }

        for (sequence, _) in removed {
            self.connection.say(&format!("* {sequence} EXPUNGE"));
        }
    }

    pub(super) fn report_flags(&mut self, state: &MessageState, with_uid: bool) {
        let sequence = self.selected.as_ref().and_then(|selected| selected.sequence_of(state.uid));
        let Some(sequence) = sequence else {
            return;
        };
        let output = self.connection.output();
        output.extend_from_slice(format!("* {sequence} FETCH (").as_bytes());
        if with_uid {
            output.extend_from_slice(format!("UID {} ", state.uid).as_bytes());
        }

        output.extend_from_slice(b"FLAGS ");
        state.flags.append_to(output);
        if self.uses_mod_sequences {
            output.extend_from_slice(format!(" MODSEQ ({})", state.mod_sequence).as_bytes());
        }

        output.extend_from_slice(b")\r\n");
    }

    pub(super) fn known_mod_sequence(&self) -> Obeyed<u64> {
        self.selected_folder().map(|selected| selected.changes_known_to)
    }
}
