#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::ops::RangeInclusive;

use uuid::Uuid;

use crate::command::{NumberSet, Numbering};
use crate::number_sets::contains;
use crate::service::{Folder, MessageState, UidSelection};

pub(crate) struct SelectedFolder {
    pub(crate) id: Uuid,
    pub(crate) is_read_only: bool,
    pub(crate) changes_known_to: u64,
    pub(crate) removals_known_to: u64,
    uids: Vec<u32>,
    reported: HashMap<u32, u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NoSuchMessage;

impl SelectedFolder {
    pub(crate) fn new(folder: &Folder, is_read_only: bool, uids: Vec<u32>) -> Self {
        Self {
            id: folder.id,
            is_read_only,
            changes_known_to: folder.mod_sequence,
            removals_known_to: folder.mod_sequence,
            uids,
            reported: HashMap::new(),
        }
    }

    pub(crate) fn message_count(&self) -> usize {
        self.uids.len()
    }

    pub(crate) fn uids(&self) -> &[u32] {
        &self.uids
    }

    fn highest_uid(&self) -> u32 {
        self.uids.last().copied().unwrap_or(0)
    }

    pub(crate) fn sequence_of(&self, uid: u32) -> Option<usize> {
        self.uids.binary_search(&uid).ok().map(|position| position + 1)
    }

    pub(crate) fn uids_of(&self, set: &NumberSet, numbering: Numbering) -> Result<Vec<u32>, NoSuchMessage> {
        self.uid_ranges_of(set, numbering).map(|ranges| self.uids_in(&ranges))
    }

    pub(crate) fn uid_ranges_of(
        &self,
        set: &NumberSet,
        numbering: Numbering,
    ) -> Result<Vec<RangeInclusive<u32>>, NoSuchMessage> {
        let count = u32::try_from(self.uids.len()).unwrap_or(u32::MAX);
        match numbering {
            Numbering::Uid => Ok(set.resolve(self.highest_uid())),
            Numbering::Sequence if count == 0 && set.ends_with_the_last_message() => Ok(Vec::new()),
            Numbering::Sequence if set.highest_number().is_some_and(|number| number > count) => Err(NoSuchMessage),
            Numbering::Sequence => {
                let uid_at = |number: &u32| self.uids[*number as usize - 1];
                let ranges = set.resolve(count);
                Ok(ranges.iter().map(|range| uid_at(range.start())..=uid_at(range.end())).collect())
            }
        }
    }

    fn uids_in(&self, ranges: &[RangeInclusive<u32>]) -> Vec<u32> {
        let mut found = Vec::new();
        for range in ranges {
            let start = self.uids.partition_point(|uid| uid < range.start());
            let end = self.uids.partition_point(|uid| uid <= range.end());
            found.extend_from_slice(&self.uids[start..end]);
        }

        found
    }

    pub(crate) fn selections(&self, uids: &[u32], largest_range: usize) -> Vec<UidSelection> {
        let largest_list = largest_range.min(UidSelection::MAX_LISTED);
        let mut selections = Vec::new();
        for uids in uids.chunks(largest_range) {
            if let Some(range) = self.as_range(uids) {
                selections.push(range);
            } else {
                let listed = |uids: &[u32]| UidSelection::Listed(uids.to_vec());
                let parts = uids.chunks(largest_list);
                selections.extend(parts.map(|uids| self.as_range(uids).unwrap_or_else(|| listed(uids))));
            }
        }

        selections
    }

    fn as_range(&self, uids: &[u32]) -> Option<UidSelection> {
        let (first, last) = (*uids.first()?, *uids.last()?);
        let length = self.sequence_of(last)? - self.sequence_of(first)? + 1;
        (length == uids.len()).then_some(UidSelection::Range(first..=last))
    }

    pub(crate) fn remove(&mut self, mut removed: Vec<u32>) -> Vec<(usize, u32)> {
        removed.sort_unstable();
        removed.dedup();
        let mut found: Vec<(usize, u32)> =
            removed.iter().filter_map(|uid| Some((self.sequence_of(*uid)?, *uid))).collect();
        if !found.is_empty() {
            self.uids.retain(|uid| removed.binary_search(uid).is_err());
            self.reported.retain(|uid, _| removed.binary_search(uid).is_err());
        }

        found.reverse();
        found
    }

    pub(crate) fn uids_missing_in(&self, present: &[MessageState]) -> Vec<u32> {
        let present: Vec<u32> = present.iter().map(|state| state.uid).collect();
        self.uids.iter().copied().filter(|uid| present.binary_search(uid).is_err()).collect()
    }

    pub(crate) fn note_reported<'s>(&mut self, states: impl IntoIterator<Item = &'s MessageState>) {
        self.reported.extend(states.into_iter().map(|state| (state.uid, state.mod_sequence)));
    }

    pub(crate) fn take_changes(&mut self, states: Vec<MessageState>) -> (bool, Vec<MessageState>) {
        let highest = self.highest_uid();
        let (new, known): (Vec<_>, Vec<_>) = states.into_iter().partition(|state| state.uid > highest);
        self.uids.extend(new.iter().map(|state| state.uid));
        let changed = known
            .into_iter()
            .filter(|state| self.sequence_of(state.uid).is_some())
            .filter(|state| self.reported.get(&state.uid) != Some(&state.mod_sequence))
            .collect();
        self.reported.clear();
        (!new.is_empty(), changed)
    }
}

pub(crate) fn uids_removed_before(
    known: Option<&NumberSet>,
    uid_next: u32,
    present: &[u32],
    removed: Option<Vec<u32>>,
) -> Vec<u32> {
    let highest = uid_next.saturating_sub(1);
    let everything = || std::iter::once(1..=highest).filter(|range| !range.is_empty()).collect();
    let known: Vec<RangeInclusive<u32>> = known.map_or_else(everything, |known| known.resolve(highest));
    let is_gone = |uid: &u32| present.binary_search(uid).is_err();
    match removed {
        Some(removed) => removed.into_iter().filter(|uid| contains(&known, *uid)).filter(is_gone).collect(),
        None => {
            let uids = known.into_iter().flat_map(|range| *range.start()..=(*range.end()).min(highest));
            uids.filter(is_gone).collect()
        }
    }
}
