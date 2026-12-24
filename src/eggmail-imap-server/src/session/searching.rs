use eggmail_mime::HeaderList;

use super::{Interruption, NO_SUCH_MESSAGE, Obeyed, Session};
use crate::command::{Criterion, Numbering};
use crate::number_sets::contains;
use crate::response::Outcome;
use crate::search::{Candidate, FoundUids};
use crate::service::{ImapMailbox, MailboxError, MessageDetails, MessageState};

const STATES_AT_ONCE: usize = 10_000;
const DETAILS_AT_ONCE: usize = 500;
const MAX_CRITERIA: usize = 500;
const MAX_SETS: usize = 50;
const MAX_TEXTS: usize = 50;

impl<M: ImapMailbox> Session<'_, M> {
    pub(super) async fn search(&mut self, numbering: Numbering, criterion: &Criterion) -> Obeyed {
        let reports_mod_sequence = criterion.uses_mod_sequences();
        self.uses_mod_sequences |= reports_mod_sequence;
        let found = self.find_uids(criterion).await?;
        let selected = self.selected_folder()?;
        let folder = selected.id;
        let selections = selected.selections(&candidates(criterion, &found, selected.uids()), STATES_AT_ONCE);
        let mut hits: Vec<(u32, u64)> = Vec::new();
        for selection in selections {
            let mut states = self.mailbox.states(folder, &selection, 0).await?;
            states.retain(|state| {
                let candidate = Candidate { state, details: None, headers: None };
                let matches = criterion.matches(candidate, &found);
                hits.extend((matches == Some(true)).then_some((state.uid, state.mod_sequence)));
                matches.is_none()
            });
            self.search_details(&states, criterion, &found, &mut hits).await?;
        }

        hits.sort_unstable();
        self.report_hits(&hits, numbering, reports_mod_sequence)?;
        Ok(Outcome::ok("The search is done"))
    }

    async fn find_uids(&self, criterion: &Criterion) -> Obeyed<FoundUids> {
        if criterion.parts().count() > MAX_CRITERIA {
            return Err(MailboxError::LimitReached("The search has too many criteria").into());
        }

        let selected = self.selected_folder()?;
        let mut found = FoundUids::default();
        for part in criterion.parts() {
            match part {
                Criterion::Messages { set, numbering } if !found.by_set.iter().any(|(known, _)| known == part) => {
                    if found.by_set.len() >= MAX_SETS {
                        return Err(MailboxError::LimitReached("The search has too many sets of messages").into());
                    }

                    let ranges = selected.uid_ranges_of(set, *numbering).map_err(|_| NO_SUCH_MESSAGE)?;
                    found.by_set.push((part.clone(), ranges));
                }
                Criterion::Words(words) if !found.by_words.iter().any(|(known, _)| known == words) => {
                    if found.by_words.len() >= MAX_TEXTS {
                        return Err(MailboxError::LimitReached("The search has too many texts").into());
                    }

                    let uids = self.mailbox.uids_with_words(selected.id, words).await?;
                    found.by_words.push((words.clone(), uids));
                }
                _ => {}
            }
        }

        Ok(found)
    }

    async fn search_details(
        &self,
        undecided: &[MessageState],
        criterion: &Criterion,
        found: &FoundUids,
        hits: &mut Vec<(u32, u64)>,
    ) -> Obeyed<()> {
        let selected = self.selected_folder()?;
        let folder = selected.id;
        let uids: Vec<u32> = undecided.iter().map(|state| state.uid).collect();
        for selection in selected.selections(&uids, DETAILS_AT_ONCE) {
            let mut details = self.mailbox.details(folder, &selection).await?;
            details.retain(|details| {
                let candidate = Candidate { state: &details.state, details: Some(details), headers: None };
                let matches = criterion.matches(candidate, found);
                hits.extend((matches == Some(true)).then_some((details.state.uid, details.state.mod_sequence)));
                matches.is_none()
            });
            self.search_headers(&details, criterion, found, hits).await?;
        }

        Ok(())
    }

    async fn search_headers(
        &self,
        undecided: &[MessageDetails],
        criterion: &Criterion,
        found: &FoundUids,
        hits: &mut Vec<(u32, u64)>,
    ) -> Obeyed<()> {
        let selected = self.selected_folder()?;
        let uids: Vec<u32> = undecided.iter().map(|details| details.state.uid).collect();
        for selection in selected.selections(&uids, DETAILS_AT_ONCE) {
            let headers = self.mailbox.headers(selected.id, &selection).await?;
            for header in headers {
                let Ok(position) = undecided.binary_search_by_key(&header.uid, |details| details.state.uid) else {
                    continue;
                };
                let details = &undecided[position];
                let (bytes, _memory) = match header.header {
                    Some(bytes) => (Some(bytes), None),
                    None => {
                        let memory = self.room_for(details.size).await?;
                        (self.mailbox.content(header.id).await?, Some(memory))
                    }
                };
                let headers = HeaderList::parse(bytes.as_deref().unwrap_or_default());
                let state = &details.state;
                let candidate = Candidate { state, details: Some(details), headers: Some(&headers) };
                if criterion.matches(candidate, found) == Some(true) {
                    hits.push((state.uid, state.mod_sequence));
                }
            }
        }

        Ok(())
    }

    fn report_hits(
        &mut self,
        hits: &[(u32, u64)],
        numbering: Numbering,
        reports_mod_sequence: bool,
    ) -> Result<(), Interruption> {
        let selected = self.selected_folder()?;
        let mut line = "* SEARCH".to_owned();
        let mut latest = None;
        for (uid, mod_sequence) in hits {
            let Some(sequence) = selected.sequence_of(*uid) else {
                continue;
            };
            line.push(' ');
            line.push_str(&match numbering {
                Numbering::Uid => uid.to_string(),
                Numbering::Sequence => sequence.to_string(),
            });
            latest = latest.max(Some(*mod_sequence));
        }

        if let Some(latest) = latest.filter(|_| reports_mod_sequence) {
            line.push_str(&format!(" (MODSEQ {latest})"));
        }

        self.connection.say(&line);
        Ok(())
    }
}

fn candidates(criterion: &Criterion, found: &FoundUids, all: &[u32]) -> Vec<u32> {
    let Criterion::All(parts) = criterion else {
        return all.to_vec();
    };
    let sets: Vec<_> = found.by_set.iter().filter(|(set, _)| parts.contains(set)).collect();
    let is_asked_for = |words: &str| parts.iter().any(|part| matches!(part, Criterion::Words(asked) if asked == words));
    let words: Vec<_> = found.by_words.iter().filter(|(words, _)| is_asked_for(words)).collect();
    let is_possible = |uid: &u32| {
        sets.iter().all(|(_, ranges)| contains(ranges, *uid))
            && words.iter().all(|(_, uids)| uids.binary_search(uid).is_ok())
    };
    all.iter().copied().filter(is_possible).collect()
}
