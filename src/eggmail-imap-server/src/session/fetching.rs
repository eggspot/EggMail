use std::borrow::Cow;
use std::ops::Range;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::MemoryReservation;
use eggmail_mime::{HeaderList, MimeMessage};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use super::{Obeyed, OpenContent, Session};
use crate::command::{ContentItem, FetchItem, Fetching, NumberSet, Numbering, Partial, SectionText};
use crate::fetch::{header_section, part_range, partial_range, section};
use crate::flags::SystemFlags;
use crate::metrics;
use crate::number_sets::compact;
use crate::response::body_structure::append_body_structure;
use crate::response::envelope::append_envelope;
use crate::response::{Outcome, append_literal_size, internal_date, without_nul};
use crate::selected::uids_removed_before;
use crate::service::{Access, FlagChange, ImapMailbox, MessageDetails, MessageState, UidSelection};

const STATES_AT_ONCE: usize = 10_000;
const DETAILS_AT_ONCE: usize = 500;
const CONTENTS_AT_ONCE: usize = 50;
const LONGEST_WAIT_FOR_MEMORY: Duration = Duration::from_secs(10);
const PAUSE_WHILE_BUSY: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Depth {
    State,
    Details,
    Content,
}

struct Plan<'f> {
    items: &'f [FetchItem],
    depth: Depth,
    reads_headers: bool,
    marks_as_seen: bool,
}

#[derive(Default)]
struct Sent {
    found: usize,
    unreadable: usize,
}

struct FetchedMessage {
    state: MessageState,
    details: Option<MessageDetails>,
    is_newly_seen: bool,
}

fn is_header_of_message(item: &ContentItem) -> bool {
    item.part.is_empty() && matches!(item.text, SectionText::Header | SectionText::Fields { .. })
}

fn content_items(items: &[FetchItem]) -> impl Iterator<Item = &ContentItem> {
    items.iter().filter_map(|item| match item {
        FetchItem::Content(content) => Some(content),
        _ => None,
    })
}

impl<'f> Plan<'f> {
    fn of(items: &'f [FetchItem]) -> Self {
        let reads_content = content_items(items).any(|item| !is_header_of_message(item));
        let reads_details = items.iter().any(|item| {
            matches!(
                item,
                FetchItem::InternalDate | FetchItem::Size | FetchItem::Envelope | FetchItem::BodyStructure { .. }
            )
        });
        let depth = match (reads_content, reads_details) {
            (true, _) => Depth::Content,
            (false, true) => Depth::Details,
            (false, false) => Depth::State,
        };
        Self {
            items,
            depth,
            reads_headers: !reads_content && content_items(items).next().is_some(),
            marks_as_seen: content_items(items).any(|item| item.marks_as_seen),
        }
    }

    fn messages_at_once(&self) -> usize {
        match self.depth {
            Depth::Content => CONTENTS_AT_ONCE,
            Depth::State if !self.reads_headers => STATES_AT_ONCE,
            Depth::State | Depth::Details => DETAILS_AT_ONCE,
        }
    }
}

impl<M: ImapMailbox> Session<'_, M> {
    pub(super) async fn fetch(&mut self, fetching: &Fetching) -> Obeyed {
        self.uses_mod_sequences |= fetching.items.contains(&FetchItem::ModSequence);
        let folder = self.selected_folder()?.id;
        let mut uids = self.uids_of(&fetching.messages, fetching.numbering)?;
        if let Some(since) = fetching.changed_since {
            if fetching.reports_vanished {
                self.report_vanished(folder, &fetching.messages, since).await?;
            }

            uids = self.changed_uids(&uids, since).await?;
        }

        let plan = Plan::of(&fetching.items);
        let mut sent = Sent::default();
        for selection in self.selected_folder()?.selections(&uids, plan.messages_at_once()) {
            self.fetch_selection(folder, &selection, &plan, &mut sent).await?;
        }

        if !content_items(&fetching.items).any(|item| item.partial.is_some()) {
            self.open_content = None;
        }

        if sent.unreadable > 0 {
            return Ok(Outcome::no("Some of the messages cannot be read right now").with_code("UNAVAILABLE"));
        }

        if sent.found < uids.len() && fetching.numbering == Numbering::Sequence {
            return Ok(Outcome::no("Some of the messages no longer exist").with_code("EXPUNGEISSUED"));
        }

        Ok(Outcome::ok("These are the messages"))
    }

    async fn report_vanished(&mut self, folder: Uuid, wanted: &NumberSet, since: u64) -> Obeyed<()> {
        let removed = self.mailbox.removed_uids(folder, since).await?;
        let folders = self.mailbox.folders().await?;
        let uid_next = folders.iter().find(|known| known.id == folder).map_or(1, |folder| folder.uid_next);
        let present = self.selected_folder()?.uids();
        let vanished = uids_removed_before(Some(wanted), uid_next, present, removed);
        if !vanished.is_empty() {
            self.connection.say(&format!("* VANISHED (EARLIER) {}", compact(vanished)));
        }

        Ok(())
    }

    async fn changed_uids(&self, uids: &[u32], since: u64) -> Obeyed<Vec<u32>> {
        let selected = self.selected_folder()?;
        let mut changed = Vec::new();
        for selection in selected.selections(uids, STATES_AT_ONCE) {
            let states = self.mailbox.states(selected.id, &selection, since).await?;
            changed.extend(states.iter().map(|state| state.uid).filter(|uid| selected.sequence_of(*uid).is_some()));
        }

        Ok(changed)
    }

    async fn fetch_selection(
        &mut self,
        folder: Uuid,
        selection: &UidSelection,
        plan: &Plan<'_>,
        sent: &mut Sent,
    ) -> Obeyed<()> {
        let mut messages = self.load(folder, selection, plan.depth).await?;
        sent.found += messages.len();
        if plan.marks_as_seen {
            self.mark_as_seen(&mut messages).await?;
        }

        let headers =
            if plan.reads_headers { self.mailbox.headers(folder, selection).await? } else { Vec::new() };
        for message in &messages {
            let uid = message.state.uid;
            let header = headers.binary_search_by_key(&uid, |header| header.uid).ok();
            let content = match header.and_then(|position| headers[position].header.clone()) {
                Some(header) => Some(header),
                None if plan.depth == Depth::Content || plan.reads_headers => {
                    let Some(content) = self.content_of(folder, message).await? else {
                        sent.unreadable += 1;
                        continue;
                    };
                    Some(content)
                }
                None => None,
            };
            self.send_message(message, content.as_ref(), plan).await?;
        }

        Ok(())
    }

    async fn load(&self, folder: Uuid, selection: &UidSelection, depth: Depth) -> Obeyed<Vec<FetchedMessage>> {
        let fetched = |state, details| FetchedMessage { state, details, is_newly_seen: false };
        if depth == Depth::State {
            let states = self.mailbox.states(folder, selection, 0).await?;
            return Ok(states.into_iter().map(|state| fetched(state, None)).collect());
        }

        let details = self.mailbox.details(folder, selection).await?;
        Ok(details.into_iter().map(|details| fetched(details.state.clone(), Some(details))).collect())
    }

    async fn mark_as_seen(&mut self, messages: &mut [FetchedMessage]) -> Obeyed<()> {
        if self.selected_folder()?.is_read_only || self.access != Access::ReadWrite {
            return Ok(());
        }

        let unseen = messages.iter().filter(|message| !message.state.flags.system.contains(SystemFlags::SEEN));
        let ids: Vec<Uuid> = unseen.map(|message| message.state.id).collect();
        if ids.is_empty() {
            return Ok(());
        }

        let change = FlagChange { set: SystemFlags::SEEN, ..FlagChange::default() };
        let changed = self.mailbox.change_flags(&ids, &change).await?.changed;
        if let Some(selected) = &mut self.selected {
            selected.note_reported(&changed);
        }

        for state in changed {
            if let Some(message) = messages.iter_mut().find(|message| message.state.id == state.id) {
                message.state = state;
                message.is_newly_seen = true;
            }
        }

        Ok(())
    }

    async fn content_of(&mut self, folder: Uuid, message: &FetchedMessage) -> Obeyed<Option<Bytes>> {
        let id = message.state.id;
        if let Some(open) = self.open_content.as_ref().filter(|open| open.message == id) {
            return Ok(Some(open.content.clone()));
        }

        self.open_content = None;
        let size = match &message.details {
            Some(details) => details.size,
            None => {
                let alone = UidSelection::Listed(vec![message.state.uid]);
                self.mailbox.details(folder, &alone).await?.first().map_or(0, |details| details.size)
            }
        };
        let memory = self.room_for(size).await?;
        let content = self.mailbox.content(id).await?;
        if let Some(content) = &content {
            self.open_content =
                Some(OpenContent { message: id, content: content.clone(), part: None, _memory: memory });
        }

        Ok(content)
    }

    pub(super) async fn room_for(&self, size: u64) -> Obeyed<MemoryReservation> {
        let give_up_at = Instant::now() + LONGEST_WAIT_FOR_MEMORY;
        loop {
            if let Some(memory) = self.memory.reserve(size) {
                return Ok(memory);
            }

            if Instant::now() >= give_up_at {
                return Err(Outcome::no("The server is busy, try again later").with_code("UNAVAILABLE").into());
            }

            sleep(PAUSE_WHILE_BUSY).await;
        }
    }

    async fn send_message(
        &mut self,
        message: &FetchedMessage,
        content: Option<&Bytes>,
        plan: &Plan<'_>,
    ) -> Obeyed<()> {
        let state = &message.state;
        let Some(sequence) = self.selected_folder()?.sequence_of(state.uid) else {
            return Ok(());
        };
        let sections = match content {
            Some(header) if plan.reads_headers => {
                let headers = HeaderList::parse(header);
                content_items(plan.items).map(|item| header_section(&headers, &item.text)).collect()
            }
            Some(content) => {
                metrics::SENT_MESSAGES.add(1);
                self.sections_of(content, plan.items)
            }
            None => Vec::new(),
        };
        let mut sections = sections.into_iter();
        self.connection.output().extend_from_slice(format!("* {sequence} FETCH (").as_bytes());
        for (position, item) in plan.items.iter().enumerate() {
            if position > 0 {
                self.connection.output().push(b' ');
            }

            match item {
                FetchItem::Content(item) => {
                    let section = sections.next().flatten();
                    self.send_section(item, section.as_deref()).await?;
                }
                item => append_item(self.connection.output(), item, state, message.details.as_ref()),
            }
        }

        if message.is_newly_seen && !plan.items.contains(&FetchItem::Flags) {
            let output = self.connection.output();
            output.push(b' ');
            append_item(output, &FetchItem::Flags, state, None);
        }

        self.connection.output().extend_from_slice(b")\r\n");
        if plan.items.contains(&FetchItem::Flags)
            && let Some(selected) = &mut self.selected
            && state.mod_sequence > selected.changes_known_to
        {
            selected.note_reported([state]);
        }

        self.connection.flush_when_large().await?;
        Ok(())
    }

    fn sections_of<'a>(&mut self, content: &'a [u8], items: &[FetchItem]) -> Vec<Option<Cow<'a, [u8]>>> {
        let mut parsed: Option<MimeMessage<'a>> = None;
        content_items(items)
            .map(|item| {
                let is_whole_part = item.text == SectionText::Everything;
                if is_whole_part && item.part.is_empty() {
                    return Some(Cow::Borrowed(content));
                }

                if let Some(range) = self.known_part(item).filter(|_| is_whole_part) {
                    return content.get(range).map(Cow::Borrowed);
                }

                let message = parsed.get_or_insert_with(|| MimeMessage::parse(content));
                if !is_whole_part {
                    return section(message, item);
                }

                let range = part_range(message, &item.part)?;
                if let Some(open) = &mut self.open_content {
                    open.part = Some((item.part.clone(), range.clone()));
                }

                content.get(range).map(Cow::Borrowed)
            })
            .collect()
    }

    fn known_part(&self, item: &ContentItem) -> Option<Range<usize>> {
        let (part, range) = self.open_content.as_ref()?.part.as_ref()?;
        (*part == item.part).then(|| range.clone())
    }

    async fn send_section(&mut self, item: &ContentItem, section: Option<&[u8]>) -> Obeyed<()> {
        let output = self.connection.output();
        output.extend_from_slice(item.label.as_bytes());
        output.push(b' ');
        let Some(section) = section else {
            output.extend_from_slice(b"NIL");
            return Ok(());
        };
        let piece = without_nul(piece_of(section, item.partial));
        append_literal_size(output, piece.len());
        self.connection.send(&piece).await?;
        Ok(())
    }
}

fn piece_of(section: &[u8], partial: Option<Partial>) -> &[u8] {
    &section[partial_range(section.len(), partial)]
}

fn append_item(output: &mut Vec<u8>, item: &FetchItem, state: &MessageState, details: Option<&MessageDetails>) {
    match (item, details) {
        (FetchItem::Uid, _) => output.extend_from_slice(format!("UID {}", state.uid).as_bytes()),
        (FetchItem::Flags, _) => {
            output.extend_from_slice(b"FLAGS ");
            state.flags.append_to(output);
        }
        (FetchItem::ModSequence, _) => {
            output.extend_from_slice(format!("MODSEQ ({})", state.mod_sequence).as_bytes());
        }
        (FetchItem::InternalDate, Some(details)) => {
            output.extend_from_slice(b"INTERNALDATE ");
            output.extend_from_slice(internal_date(details.received_at).as_bytes());
        }
        (FetchItem::Size, Some(details)) => {
            output.extend_from_slice(format!("RFC822.SIZE {}", details.size).as_bytes());
        }
        (FetchItem::Envelope, Some(details)) => {
            output.extend_from_slice(b"ENVELOPE ");
            append_envelope(output, &details.envelope);
        }
        (FetchItem::BodyStructure { is_extensible }, Some(details)) => {
            output.extend_from_slice(if *is_extensible { &b"BODYSTRUCTURE "[..] } else { b"BODY " });
            append_body_structure(output, &details.structure.root, *is_extensible);
        }
        _ => {}
    }
}
