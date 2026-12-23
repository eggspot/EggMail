use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use eggmail_imap_server::{
    Access, CopiedMessage, FlagChange, FlagSet, FlagsChanged, Folder, FolderWatch, ImapMailbox, MailboxError,
    MessageDetails, MessageHeader, MessageState, NewMessage, Quota, SpecialUse, SystemFlags, UidSelection,
};
use eggmail_mime::structure::MessageEnvelope;
use eggmail_mime::{MessageStructure, MimeMessage, date};
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::sync::watch;
use uuid::Uuid;

pub(crate) const RECEIVED_AT: OffsetDateTime = datetime!(2026-12-05 03:04:05 UTC);

#[derive(Debug, Clone)]
struct FakeMessage {
    id: Uuid,
    uid: u32,
    mod_sequence: u64,
    flags: FlagSet,
    received_at: OffsetDateTime,
    content: Bytes,
}

#[derive(Debug, Clone)]
struct FakeFolder {
    folder: Folder,
    messages: Vec<FakeMessage>,
    removed: Vec<(u64, u32)>,
}

struct State {
    folders: Vec<FakeFolder>,
    mod_sequence: u64,
    next_id: u128,
    access: Access,
    quota: Quota,
    remembers_removals: bool,
    has_header_blocks: bool,
    is_reachable: bool,
    lost_contents: Vec<Uuid>,
    content_reads: usize,
    answer_delay: Duration,
}

#[derive(Clone)]
pub(crate) struct FakeMailbox {
    state: Arc<Mutex<State>>,
    changes: Arc<watch::Sender<u64>>,
}

type Answer<T> = Result<T, MailboxError>;

fn is_selected(uids: &UidSelection, uid: u32) -> bool {
    match uids {
        UidSelection::Range(range) => range.contains(&uid),
        UidSelection::Listed(listed) => listed.contains(&uid),
    }
}

impl FakeMessage {
    fn state(&self) -> MessageState {
        MessageState { uid: self.uid, id: self.id, mod_sequence: self.mod_sequence, flags: self.flags.clone() }
    }

    fn details(&self) -> MessageDetails {
        let message = MimeMessage::parse(&self.content);
        let envelope = MessageEnvelope::of(message.headers(), message.limits());
        MessageDetails {
            state: self.state(),
            received_at: self.received_at,
            sent_at: envelope.date.as_deref().and_then(date::parse),
            size: self.content.len() as u64,
            structure: MessageStructure::of(&message),
            envelope,
        }
    }
}

impl State {
    fn new() -> Self {
        let mut state = Self {
            folders: Vec::new(),
            mod_sequence: 1,
            next_id: 1,
            access: Access::ReadWrite,
            quota: Quota { used_bytes: 1500, limit_bytes: Some(1024 * 1024) },
            remembers_removals: true,
            has_header_blocks: true,
            is_reachable: true,
            lost_contents: Vec::new(),
            content_reads: 0,
            answer_delay: Duration::ZERO,
        };
        let standard = [
            ("INBOX", None),
            ("Sent", Some(SpecialUse::Sent)),
            ("Trash", Some(SpecialUse::Trash)),
            ("Work/2026", None),
        ];
        for (name, special_use) in standard {
            state.add_folder(name, special_use);
        }

        state
    }

    fn next_id(&mut self) -> Uuid {
        self.next_id += 1;
        Uuid::from_u128(self.next_id)
    }

    fn next_change(&mut self) -> u64 {
        self.mod_sequence += 1;
        self.mod_sequence
    }

    fn add_folder(&mut self, name: &str, special_use: Option<SpecialUse>) {
        let folder = Folder {
            id: self.next_id(),
            name: name.to_owned(),
            special_use,
            uid_validity: 700,
            uid_next: 1,
            message_count: 0,
            unseen_count: 0,
            is_subscribed: true,
            mod_sequence: self.next_change(),
        };
        self.folders.push(FakeFolder { folder, messages: Vec::new(), removed: Vec::new() });
    }

    fn folder(&mut self, id: Uuid) -> Answer<&mut FakeFolder> {
        self.folders.iter_mut().find(|folder| folder.folder.id == id).ok_or(MailboxError::FolderNotFound)
    }

    fn named(&mut self, name: &str) -> &mut FakeFolder {
        self.folders.iter_mut().find(|folder| folder.folder.name == name).expect("a folder of this name")
    }

    fn add(&mut self, folder: Uuid, message: NewMessage) -> Answer<u32> {
        let (id, mod_sequence) = (self.next_id(), self.next_change());
        let folder = self.folder(folder)?;
        let uid = folder.folder.uid_next;
        folder.folder.uid_next += 1;
        folder.folder.mod_sequence = mod_sequence;
        folder.messages.push(FakeMessage {
            id,
            uid,
            mod_sequence,
            flags: message.flags,
            received_at: message.received_at.unwrap_or(RECEIVED_AT),
            content: message.content,
        });
        Ok(uid)
    }

    fn remove(&mut self, ids: &[Uuid]) -> Vec<(u32, FakeMessage)> {
        let mod_sequence = self.next_change();
        let mut removed = Vec::new();
        for folder in &mut self.folders {
            let (gone, kept): (Vec<_>, Vec<_>) =
                folder.messages.drain(..).partition(|message| ids.contains(&message.id));
            folder.messages = kept;
            if !gone.is_empty() {
                folder.folder.mod_sequence = mod_sequence;
            }

            folder.removed.extend(gone.iter().map(|message| (mod_sequence, message.uid)));
            removed.extend(gone.into_iter().map(|message| (message.uid, message)));
        }

        removed
    }

    fn change_flags(&mut self, ids: &[Uuid], change: &FlagChange) -> FlagsChanged {
        let mut outcome = FlagsChanged::default();
        let mod_sequence = self.next_change();
        for folder in &mut self.folders {
            for message in folder.messages.iter_mut().filter(|message| ids.contains(&message.id)) {
                if change.unchanged_since.is_some_and(|since| message.mod_sequence > since) {
                    outcome.modified_meanwhile.push(message.id);
                    continue;
                }

                let before = message.flags.clone();
                let flags = &mut message.flags;
                flags.system = flags.system.without(change.clear) | change.set;
                flags.keywords.retain(|keyword| !change.remove_keywords.contains(keyword));
                let added = change.add_keywords.iter().filter(|keyword| !flags.has_keyword(keyword));
                let added: Vec<String> = added.cloned().collect();
                flags.keywords.extend(added);
                if message.flags == before {
                    continue;
                }

                message.mod_sequence = mod_sequence;
                folder.folder.mod_sequence = mod_sequence;
                outcome.changed.push(message.state());
            }
        }

        outcome
    }
}

impl FakeMailbox {
    pub(crate) fn new() -> Self {
        Self { state: Arc::new(Mutex::new(State::new())), changes: Arc::new(watch::Sender::new(0)) }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn reach(&self) -> Answer<MutexGuard<'_, State>> {
        let delay = self.state().answer_delay;
        tokio::time::sleep(delay).await;
        let state = self.state();
        if state.is_reachable { Ok(state) } else { Err(MailboxError::Unavailable(Box::new(io::Error::other("down")))) }
    }

    fn tell_watchers(&self) {
        self.changes.send_modify(|round| *round += 1);
    }

    pub(crate) fn add(&self, folder: &str, content: &str) -> u32 {
        self.add_flagged(folder, SystemFlags::NONE, content)
    }

    pub(crate) fn add_flagged(&self, folder: &str, system: SystemFlags, content: &str) -> u32 {
        let mut state = self.state();
        let id = state.named(folder).folder.id;
        let flags = FlagSet { system, keywords: Vec::new() };
        let content = Bytes::from(content.to_owned());
        let uid = state.add(id, NewMessage { content, flags, received_at: None }).expect("a stored message");
        drop(state);
        self.tell_watchers();
        uid
    }

    fn ids_of(&self, folder: &str, uids: &[u32]) -> Vec<Uuid> {
        let mut state = self.state();
        let messages = state.named(folder).messages.iter();
        messages.filter(|message| uids.contains(&message.uid)).map(|message| message.id).collect()
    }

    pub(crate) fn remove(&self, folder: &str, uids: &[u32]) {
        let ids = self.ids_of(folder, uids);
        self.state().remove(&ids);
        self.tell_watchers();
    }

    pub(crate) fn flag(&self, folder: &str, uids: &[u32], set: SystemFlags) {
        let ids = self.ids_of(folder, uids);
        self.state().change_flags(&ids, &FlagChange { set, ..FlagChange::default() });
        self.tell_watchers();
    }

    pub(crate) fn remove_folder(&self, name: &str) {
        self.state().folders.retain(|folder| folder.folder.name != name);
        self.tell_watchers();
    }

    pub(crate) fn flags_in(&self, folder: &str) -> Vec<(u32, FlagSet)> {
        let mut state = self.state();
        state.named(folder).messages.iter().map(|message| (message.uid, message.flags.clone())).collect()
    }

    pub(crate) fn contents_of(&self, folder: &str) -> Vec<String> {
        let mut state = self.state();
        let messages = state.named(folder).messages.iter();
        messages.map(|message| String::from_utf8_lossy(&message.content).into_owned()).collect()
    }

    pub(crate) fn mod_sequence(&self) -> u64 {
        self.state().mod_sequence
    }

    pub(crate) fn content_reads(&self) -> usize {
        self.state().content_reads
    }

    pub(crate) fn set_access(&self, access: Access) {
        self.state().access = access;
    }

    pub(crate) fn set_reachable(&self, is_reachable: bool) {
        self.state().is_reachable = is_reachable;
    }

    pub(crate) fn set_quota_limit(&self, limit_bytes: Option<u64>) {
        self.state().quota.limit_bytes = limit_bytes;
    }

    pub(crate) fn forget_removals(&self) {
        self.state().remembers_removals = false;
    }

    pub(crate) fn forget_header_blocks(&self) {
        self.state().has_header_blocks = false;
    }

    pub(crate) fn lose_content(&self, folder: &str, uid: u32) {
        let ids = self.ids_of(folder, &[uid]);
        self.state().lost_contents.extend(ids);
    }

    pub(crate) fn answer_after(&self, delay: Duration) {
        self.state().answer_delay = delay;
    }
}

pub(crate) struct FakeWatch(watch::Receiver<u64>);

impl FolderWatch for FakeWatch {
    async fn changed(&mut self) -> bool {
        self.0.changed().await.is_ok()
    }
}

impl ImapMailbox for FakeMailbox {
    type Watch = FakeWatch;

    async fn access(&self) -> Answer<Access> {
        Ok(self.state().access)
    }

    async fn watch(&self) -> Answer<FakeWatch> {
        Ok(FakeWatch(self.changes.subscribe()))
    }

    async fn quota(&self) -> Answer<Quota> {
        Ok(self.reach().await?.quota)
    }

    async fn folders(&self) -> Answer<Vec<Folder>> {
        let state = self.reach().await?;
        let with_counts = |folder: &FakeFolder| {
            let is_unseen = |message: &&FakeMessage| !message.flags.system.contains(SystemFlags::SEEN);
            Folder {
                message_count: folder.messages.len() as u32,
                unseen_count: folder.messages.iter().filter(is_unseen).count() as u32,
                ..folder.folder.clone()
            }
        };
        Ok(state.folders.iter().map(with_counts).collect())
    }

    async fn create_folder(&self, name: &str) -> Answer<()> {
        let mut state = self.reach().await?;
        if state.folders.iter().any(|folder| folder.folder.name == name) {
            return Err(MailboxError::FolderExists);
        }

        state.add_folder(name, None);
        Ok(())
    }

    async fn rename_folder(&self, folder: Uuid, name: &str) -> Answer<()> {
        let mut state = self.reach().await?;
        let folder = &mut state.folder(folder)?.folder;
        if folder.name == "INBOX" {
            return Err(MailboxError::NotPossible("This folder keeps its name"));
        }

        folder.name = name.to_owned();
        Ok(())
    }

    async fn set_subscribed(&self, folder: Uuid, is_subscribed: bool) -> Answer<()> {
        self.reach().await?.folder(folder)?.folder.is_subscribed = is_subscribed;
        Ok(())
    }

    async fn delete_folder(&self, folder: Uuid) -> Answer<()> {
        self.reach().await?.folders.retain(|known| known.folder.id != folder);
        Ok(())
    }

    async fn states(&self, folder: Uuid, uids: &UidSelection, changed_since: u64) -> Answer<Vec<MessageState>> {
        let mut state = self.reach().await?;
        let messages = state.folder(folder)?.messages.iter();
        let wanted =
            messages.filter(|message| is_selected(uids, message.uid) && message.mod_sequence > changed_since);
        Ok(wanted.map(FakeMessage::state).collect())
    }

    async fn removed_uids(&self, folder: Uuid, since: u64) -> Answer<Option<Vec<u32>>> {
        let mut state = self.reach().await?;
        if !state.remembers_removals {
            return Ok(None);
        }

        let removed = state.folder(folder)?.removed.iter();
        Ok(Some(removed.filter(|(at, _)| *at > since).map(|(_, uid)| *uid).collect()))
    }

    async fn details(&self, folder: Uuid, uids: &UidSelection) -> Answer<Vec<MessageDetails>> {
        let mut state = self.reach().await?;
        let messages = state.folder(folder)?.messages.iter();
        Ok(messages.filter(|message| is_selected(uids, message.uid)).map(FakeMessage::details).collect())
    }

    async fn headers(&self, folder: Uuid, uids: &UidSelection) -> Answer<Vec<MessageHeader>> {
        let mut state = self.reach().await?;
        let has_blocks = state.has_header_blocks;
        let block_of = |message: &FakeMessage| {
            let end = message.content.windows(4).position(|window| window == b"\r\n\r\n")?;
            has_blocks.then(|| message.content.slice(..end + 4))
        };
        let messages = state.folder(folder)?.messages.iter();
        Ok(messages
            .filter(|message| is_selected(uids, message.uid))
            .map(|message| MessageHeader { uid: message.uid, id: message.id, header: block_of(message) })
            .collect())
    }

    async fn content(&self, message: Uuid) -> Answer<Option<Bytes>> {
        let mut state = self.reach().await?;
        state.content_reads += 1;
        if state.lost_contents.contains(&message) {
            return Ok(None);
        }

        let mut messages = state.folders.iter().flat_map(|folder| &folder.messages);
        Ok(messages.find(|known| known.id == message).map(|message| message.content.clone()))
    }

    async fn uids_with_words(&self, folder: Uuid, words: &str) -> Answer<Vec<u32>> {
        let mut state = self.reach().await?;
        let has_words = |message: &&FakeMessage| String::from_utf8_lossy(&message.content).contains(words);
        Ok(state.folder(folder)?.messages.iter().filter(has_words).map(|message| message.uid).collect())
    }

    async fn change_flags(&self, messages: &[Uuid], change: &FlagChange) -> Answer<FlagsChanged> {
        let outcome = self.reach().await?.change_flags(messages, change);
        self.tell_watchers();
        Ok(outcome)
    }

    async fn copy(&self, messages: &[Uuid], to_folder: Uuid) -> Answer<Vec<CopiedMessage>> {
        let mut state = self.reach().await?;
        let all = state.folders.iter().flat_map(|folder| &folder.messages);
        let originals: Vec<FakeMessage> = all.filter(|message| messages.contains(&message.id)).cloned().collect();
        let mut copied = Vec::new();
        for FakeMessage { uid, flags, received_at, content, .. } in originals {
            let copy = NewMessage { content, flags, received_at: Some(received_at) };
            copied.push(CopiedMessage { from_uid: uid, to_uid: state.add(to_folder, copy)? });
        }

        drop(state);
        self.tell_watchers();
        Ok(copied)
    }

    async fn move_to(&self, messages: &[Uuid], to_folder: Uuid) -> Answer<Vec<CopiedMessage>> {
        let moved = self.copy(messages, to_folder).await?;
        self.delete(messages).await?;
        Ok(moved)
    }

    async fn delete(&self, messages: &[Uuid]) -> Answer<()> {
        self.reach().await?.remove(messages);
        self.tell_watchers();
        Ok(())
    }

    async fn append(&self, folder: Uuid, message: NewMessage) -> Answer<u32> {
        let mut state = self.reach().await?;
        if state.quota.limit_bytes.is_some_and(|limit| message.content.len() as u64 > limit) {
            return Err(MailboxError::OverQuota);
        }

        let uid = state.add(folder, message)?;
        drop(state);
        self.tell_watchers();
        Ok(uid)
    }
}
