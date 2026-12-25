use std::collections::{HashMap, HashSet, VecDeque};

use serde::de::DeserializeOwned;

use crate::changes::ChangeKind;
use crate::error::Result;
use crate::exchange::{
    Announced, Answer, ChangedAnswer, ChangesPage, Event, Header, Listing, Made, MailboxListing, Request, ThreadAnswer,
    encoded,
};
use crate::model::{Folder, Message, MessageSummary};
use crate::outgoing::{Outgoing, OutgoingState};
use crate::store::Store;

const PREFIX: &str = "/api/v1/mail";
const READS_AT_ONCE: usize = 4;
const PAGE: u32 = 100;
const SEARCHED: u32 = 50;
const FIRST_PAUSE_MS: i64 = 2_000;
const LONGEST_PAUSE_MS: i64 = 5 * 60 * 1_000;
const JSON: &str = "application/json";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Read {
    Mailboxes,
    Folders { mailbox_id: String },
    Page { mailbox_id: String, folder_id: String },
    Changes { mailbox_id: String },
    Message { mailbox_id: String, message_id: String },
    Conversation { mailbox_id: String, thread_id: String, folder_id: Option<String> },
    Search { mailbox_id: String, text: String },
    Resource { path: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Work {
    Read(Read),
    Change { mailbox_id: String, id: i64 },
    Upload { mailbox_id: String, id: String, file: String },
    Save { mailbox_id: String, id: String, version: i64 },
    Send { mailbox_id: String, id: String },
    Call,
}

struct Call {
    id: u64,
    method: String,
    path: String,
    body: Option<String>,
}

pub struct Engine {
    store: Store,
    reads: VecDeque<Read>,
    calls: VecDeque<Call>,
    in_flight: HashMap<u64, Work>,
    asked_again: HashSet<Read>,
    searches: HashMap<(String, String), Vec<MessageSummary>>,
    last_id: u64,
    is_online: bool,
    has_token: bool,
    not_before: i64,
    pause: i64,
}

impl Work {
    fn mailbox_with_change(&self) -> Option<&str> {
        match self {
            Self::Change { mailbox_id, .. } => Some(mailbox_id),
            _ => None,
        }
    }

    fn mailbox_with_outgoing(&self) -> Option<&str> {
        match self {
            Self::Upload { mailbox_id, .. } | Self::Save { mailbox_id, .. } | Self::Send { mailbox_id, .. } => {
                Some(mailbox_id)
            }
            _ => None,
        }
    }
}

impl Engine {
    pub fn new(store: Store) -> Self {
        Self {
            store,
            reads: VecDeque::new(),
            calls: VecDeque::new(),
            in_flight: HashMap::new(),
            asked_again: HashSet::new(),
            searches: HashMap::new(),
            last_id: 0,
            is_online: true,
            has_token: true,
            not_before: 0,
            pause: FIRST_PAUSE_MS,
        }
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn is_online(&self) -> bool {
        self.is_online
    }

    pub fn refresh(&mut self) {
        self.want(Read::Mailboxes);
    }

    pub fn open_folder(&mut self, mailbox_id: &str, folder_id: &str) -> Result<()> {
        if matches!(self.store.next_page(mailbox_id, folder_id)?, Some(None)) {
            self.want_page(mailbox_id, folder_id);
        }

        Ok(())
    }

    pub fn load_older(&mut self, mailbox_id: &str, folder_id: &str) -> Result<()> {
        if self.store.next_page(mailbox_id, folder_id)?.is_some() {
            self.want_page(mailbox_id, folder_id);
        }

        Ok(())
    }

    pub fn open_conversation(&mut self, mailbox_id: &str, thread_id: &str, folder_id: Option<&str>) {
        self.want(Read::Conversation {
            mailbox_id: mailbox_id.to_owned(),
            thread_id: thread_id.to_owned(),
            folder_id: folder_id.map(str::to_owned),
        });
    }

    pub fn open_message(&mut self, mailbox_id: &str, message_id: &str, now_ms: i64) -> Result<Option<Message>> {
        let known = self.store.message(mailbox_id, message_id, now_ms)?;
        if known.is_none() {
            let (mailbox_id, message_id) = (mailbox_id.to_owned(), message_id.to_owned());
            self.want(Read::Message { mailbox_id, message_id });
        }

        Ok(known)
    }

    pub fn search(&mut self, mailbox_id: &str, text: &str) {
        self.want(Read::Search { mailbox_id: mailbox_id.to_owned(), text: text.to_owned() });
    }

    pub fn found(&self, mailbox_id: &str, text: &str) -> Option<&Vec<MessageSummary>> {
        self.searches.get(&(mailbox_id.to_owned(), text.to_owned()))
    }

    pub fn open_resource(&mut self, path: &str) -> Result<Option<String>> {
        self.want(Read::Resource { path: path.to_owned() });
        self.store.resource(path)
    }

    pub fn call(&mut self, method: &str, path: &str, body: Option<String>) -> u64 {
        let id = self.next_id();
        self.calls.push_back(Call { id, method: method.to_owned(), path: path.to_owned(), body });
        id
    }

    pub fn undo_change(&self, mailbox_id: &str, id: i64) -> Result<bool> {
        let is_leaving =
            self.in_flight.values().any(|work| matches!(work, Work::Change { id: leaving, .. } if *leaving == id));
        if is_leaving { Ok(false) } else { self.store.drop_change(mailbox_id, id) }
    }

    pub fn take_back(&self, id: &str, now_ms: i64) -> Result<Option<Outgoing>> {
        let is_leaving =
            self.in_flight.values().any(|work| matches!(work, Work::Send { id: leaving, .. } if leaving == id));
        let Some(waiting) = self.store.outgoing_by_id(id)?.filter(|_| !is_leaving) else {
            return Ok(None);
        };
        let Outgoing { mailbox_id, composition, .. } = &waiting.outgoing;
        self.store.set_outgoing(id, mailbox_id, composition, OutgoingState::Editing, now_ms)?;
        Ok(self.store.outgoing_by_id(id)?.map(|waiting| waiting.outgoing))
    }

    pub fn follow(&mut self, announced: &[Announced]) -> Result<()> {
        let known = self.store.mailboxes()?;
        let is_same = known.len() == announced.len()
            && announced.iter().all(|each| known.iter().any(|mailbox| mailbox.id == each.mailbox_id));
        if !is_same {
            self.want(Read::Mailboxes);
        }

        self.follow_some(announced)
    }

    pub fn follow_some(&mut self, announced: &[Announced]) -> Result<()> {
        for Announced { mailbox_id, change_sequence } in announced {
            if self.store.since(mailbox_id)?.is_some_and(|since| since < *change_sequence) {
                self.want(Read::Changes { mailbox_id: mailbox_id.clone() });
            }
        }

        Ok(())
    }

    pub fn set_online(&mut self, is_online: bool) -> Vec<Event> {
        if is_online {
            self.not_before = 0;
            self.pause = FIRST_PAUSE_MS;
        }

        self.note_connection(is_online)
    }

    pub fn token_renewed(&mut self) {
        self.has_token = true;
    }

    pub fn next_look(&self, now_ms: i64) -> Result<Option<i64>> {
        let waiting = self.store.next_time(now_ms)?;
        let paused = (self.not_before > now_ms).then_some(self.not_before);
        Ok(match (waiting, paused) {
            (Some(waiting), Some(paused)) => Some(waiting.max(paused)),
            (waiting, paused) => waiting.or(paused),
        })
    }

    pub fn take_requests(&mut self, now_ms: i64) -> Result<Vec<Request>> {
        if !self.has_token || now_ms < self.not_before {
            return Ok(Vec::new());
        }

        let mut requests = Vec::new();
        while let Some(call) = self.calls.pop_front() {
            self.in_flight.insert(call.id, Work::Call);
            requests.push(request(call.id, &call.method, call.path, call.body));
        }

        while self.reads_in_flight() < READS_AT_ONCE {
            let Some(read) = self.reads.pop_front() else {
                break;
            };
            let id = self.next_id();
            let path = self.path_of(&read)?;
            self.in_flight.insert(id, Work::Read(read));
            requests.push(request(id, "GET", path, None));
        }

        for mailbox in self.store.mailboxes()? {
            requests.extend(self.next_change(&mailbox.id, now_ms)?);
            requests.extend(self.next_outgoing(&mailbox.id, now_ms)?);
        }

        Ok(requests)
    }

    pub fn finish(&mut self, id: u64, answer: &Answer, now_ms: i64) -> Result<Vec<Event>> {
        let Some(work) = self.in_flight.remove(&id) else {
            return Ok(Vec::new());
        };
        let mut events = self.note_connection(answer.status != 0);
        if answer.status == 401 && work != Work::Call {
            self.put_back(work);
            self.has_token = false;
            events.push(Event::TokenRefused);
            return Ok(events);
        }

        if answer.status == 0 {
            self.not_before = now_ms + self.pause;
            self.pause = (self.pause * 2).min(LONGEST_PAUSE_MS);
        } else {
            self.pause = FIRST_PAUSE_MS;
        }

        self.store.begin()?;
        match self.apply(id, work, answer, now_ms, &mut events) {
            Ok(()) => self.store.commit()?,
            Err(error) => {
                self.store.roll_back();
                return Err(error);
            }
        }

        Ok(events)
    }

    fn apply(&mut self, id: u64, work: Work, answer: &Answer, now_ms: i64, events: &mut Vec<Event>) -> Result<()> {
        match work {
            Work::Read(read) => self.finish_read(read, answer, now_ms, events),
            Work::Change { mailbox_id, id } => self.finish_change(&mailbox_id, id, answer, now_ms, events),
            Work::Upload { mailbox_id, id, file } => {
                if answer.is_success()
                    && let Some(upload_id) = read::<Made>(answer)?.id
                {
                    self.store.set_upload(&id, &file, &upload_id, now_ms)?;
                } else {
                    self.leave_outgoing(&id, answer, now_ms)?;
                }

                events.push(Event::OutboxChanged { mailbox_id });
                Ok(())
            }
            Work::Save { mailbox_id, id, version } => {
                match answer.is_success().then(|| read::<Made>(answer)).transpose()?.and_then(|made| made.id) {
                    Some(draft_id) => self.store.finish_saving(&id, version, &draft_id)?,
                    None => self.leave_outgoing(&id, answer, now_ms)?,
                }

                self.want(Read::Changes { mailbox_id: mailbox_id.clone() });
                events.push(Event::OutboxChanged { mailbox_id });
                Ok(())
            }
            Work::Send { mailbox_id, id } => {
                if answer.is_success() {
                    self.store.forget_outgoing(&id)?;
                    self.want(Read::Changes { mailbox_id: mailbox_id.clone() });
                } else {
                    self.leave_outgoing(&id, answer, now_ms)?;
                }

                events.push(Event::OutboxChanged { mailbox_id });
                Ok(())
            }
            Work::Call => {
                events.push(Event::CallFinished { call_id: id, status: answer.status, body: answer.body.clone() });
                Ok(())
            }
        }
    }

    fn finish_read(&mut self, wanted: Read, answer: &Answer, now_ms: i64, events: &mut Vec<Event>) -> Result<()> {
        if self.asked_again.remove(&wanted) {
            self.want(wanted.clone());
        }

        if !answer.is_success() {
            if answer.is_passing() {
                self.want(wanted);
                self.wait_for(answer, now_ms);
            } else {
                self.give_up(wanted, answer, events)?;
            }

            return Ok(());
        }

        match wanted {
            Read::Mailboxes => {
                let mailboxes = read::<MailboxListing>(answer)?.items;
                self.store.set_mailboxes(&mailboxes)?;
                for mailbox in mailboxes {
                    match self.store.since(&mailbox.id)? {
                        None => {
                            self.store.set_since(&mailbox.id, mailbox.change_sequence)?;
                            self.want(Read::Folders { mailbox_id: mailbox.id });
                        }
                        Some(since) if since < mailbox.change_sequence => {
                            self.want(Read::Changes { mailbox_id: mailbox.id });
                        }
                        Some(_) => {}
                    }
                }

                events.push(Event::MailboxesChanged);
            }
            Read::Folders { mailbox_id } => {
                self.store.set_folders(&mailbox_id, &read::<Listing<Folder>>(answer)?.items)?;
                events.push(Event::FoldersChanged { mailbox_id });
            }
            Read::Page { mailbox_id, folder_id } => {
                let page = read::<Listing<MessageSummary>>(answer)?;
                self.store.extend_folder(&mailbox_id, &folder_id, &page.items, page.next_cursor.as_deref())?;
                events.push(Event::MessagesChanged { mailbox_id });
            }
            Read::Changes { mailbox_id } => self.finish_changes(mailbox_id, &read(answer)?, events)?,
            Read::Message { mailbox_id, message_id } => {
                let message = read::<Message>(answer)?;
                self.store.set_body(&mailbox_id, &message, now_ms)?;
                events.push(Event::MessageLoaded { mailbox_id, message_id });
            }
            Read::Conversation { mailbox_id, .. } => {
                for message in &read::<ThreadAnswer>(answer)?.messages {
                    self.store.set_message(&mailbox_id, message)?;
                }

                events.push(Event::MessagesChanged { mailbox_id });
            }
            Read::Search { mailbox_id, text } => {
                let found = read::<Listing<MessageSummary>>(answer)?.items;
                self.searches.insert((mailbox_id.clone(), text.clone()), found);
                events.push(Event::SearchFinished { mailbox_id, text });
            }
            Read::Resource { path } => {
                if self.store.set_resource(&path, &answer.body, now_ms)? {
                    events.push(Event::ResourceLoaded { path });
                }
            }
        }

        Ok(())
    }

    fn finish_changes(&mut self, mailbox_id: String, page: &ChangesPage, events: &mut Vec<Event>) -> Result<()> {
        if page.needs_resync {
            let opened = self.store.opened_folders(&mailbox_id)?;
            self.store.start_over(&mailbox_id)?;
            for folder_id in opened {
                self.want_page(&mailbox_id, &folder_id);
            }
        }

        if !page.folders.is_empty() {
            self.store.set_folders(&mailbox_id, &page.folders)?;
        }

        self.store.follow(&mailbox_id, &page.messages, &page.removals)?;
        self.store.set_since(&mailbox_id, page.next_since)?;
        if page.has_more {
            self.want(Read::Changes { mailbox_id: mailbox_id.clone() });
        }

        events.push(Event::FoldersChanged { mailbox_id: mailbox_id.clone() });
        events.push(Event::MessagesChanged { mailbox_id });
        Ok(())
    }

    fn give_up(&mut self, wanted: Read, answer: &Answer, events: &mut Vec<Event>) -> Result<()> {
        match wanted {
            Read::Message { mailbox_id, message_id } if answer.status == 404 => {
                self.store.forget_message(&mailbox_id, &message_id)?;
                events.push(Event::MessageGone { mailbox_id: mailbox_id.clone(), message_id });
                events.push(Event::MessagesChanged { mailbox_id });
            }
            Read::Search { mailbox_id, text } => {
                self.searches.insert((mailbox_id.clone(), text.clone()), Vec::new());
                events.push(Event::SearchFinished { mailbox_id, text });
            }
            Read::Mailboxes | Read::Resource { .. } => {}
            _ => self.want(Read::Mailboxes),
        }

        Ok(())
    }

    fn finish_change(
        &mut self,
        mailbox_id: &str,
        id: i64,
        answer: &Answer,
        now_ms: i64,
        events: &mut Vec<Event>,
    ) -> Result<()> {
        if answer.is_success() {
            let is_update = self.store.change(id)?.is_some_and(|waiting| waiting.change.kind() == ChangeKind::Update);
            let changed = if is_update { read::<ChangedAnswer>(answer)?.changed } else { Vec::new() };
            self.store.finish_change(mailbox_id, id, &changed)?;
            self.want(Read::Changes { mailbox_id: mailbox_id.to_owned() });
        } else if answer.is_passing() {
            let attempts = self.store.change(id)?.map_or(0, |waiting| waiting.attempts);
            self.store.put_off_change(id, now_ms + pause_after(attempts, answer))?;
        } else {
            self.store.drop_change(mailbox_id, id)?;
            events.push(Event::ChangeRefused { mailbox_id: mailbox_id.to_owned(), problem: answer.problem() });
        }

        events.push(Event::FoldersChanged { mailbox_id: mailbox_id.to_owned() });
        events.push(Event::MessagesChanged { mailbox_id: mailbox_id.to_owned() });
        Ok(())
    }

    fn leave_outgoing(&self, id: &str, answer: &Answer, now_ms: i64) -> Result<()> {
        let Some(waiting) = self.store.outgoing_by_id(id)? else {
            return Ok(());
        };
        if answer.is_passing() || answer.is_success() {
            self.store.put_off_outgoing(id, now_ms + pause_after(waiting.attempts, answer))
        } else {
            self.store.refuse_outgoing(id, &answer.problem())
        }
    }

    fn next_change(&mut self, mailbox_id: &str, now_ms: i64) -> Result<Option<Request>> {
        if self.in_flight.values().any(|work| work.mailbox_with_change() == Some(mailbox_id)) {
            return Ok(None);
        }

        let Some(id) = self.store.first_change(mailbox_id, now_ms)? else {
            return Ok(None);
        };
        let Some(waiting) = self.store.change(id)? else {
            return Ok(None);
        };
        let request_id = self.next_id();
        let path = format!("{PREFIX}/mailboxes/{mailbox_id}/{}", waiting.change.path());
        self.in_flight.insert(request_id, Work::Change { mailbox_id: mailbox_id.to_owned(), id: waiting.id });
        Ok(Some(request(request_id, "POST", path, Some(waiting.change.body().to_string()))))
    }

    fn next_outgoing(&mut self, mailbox_id: &str, now_ms: i64) -> Result<Option<Request>> {
        if self.in_flight.values().any(|work| work.mailbox_with_outgoing() == Some(mailbox_id)) {
            return Ok(None);
        }

        let Some(id) = self.store.next_outgoing(mailbox_id, now_ms)? else {
            return Ok(None);
        };
        let Some(waiting) = self.store.outgoing_by_id(&id)? else {
            return Ok(None);
        };
        let request_id = self.next_id();
        let mailbox_id = mailbox_id.to_owned();
        let base = format!("{PREFIX}/mailboxes/{mailbox_id}");
        let composition = &waiting.outgoing.composition;
        if let Some(attachment) = composition.next_upload(now_ms).map(|position| &composition.attachments[position]) {
            let file = attachment.file.clone().unwrap_or_default();
            let request = Request {
                id: request_id,
                method: "POST".to_owned(),
                path: format!("{base}/uploads?fileName={}", encoded(&attachment.file_name)),
                headers: vec![header("Content-Type", &attachment.content_type)],
                body: None,
                file: Some(file.clone()),
            };
            self.in_flight.insert(request_id, Work::Upload { mailbox_id, id, file });
            return Ok(Some(request));
        }

        if waiting.outgoing.state == OutgoingState::Waiting {
            let body = composition.body(waiting.draft_id.as_deref()).to_string();
            let mut request = request(request_id, "POST", format!("{base}/send"), Some(body));
            request.headers.push(header("Idempotency-Key", &id));
            self.in_flight.insert(request_id, Work::Send { mailbox_id, id });
            return Ok(Some(request));
        }

        let (method, path) = match &waiting.draft_id {
            Some(draft_id) => ("PUT", format!("{base}/drafts/{draft_id}")),
            None => ("POST", format!("{base}/drafts")),
        };
        let body = composition.body(None).to_string();
        self.in_flight.insert(request_id, Work::Save { mailbox_id, id, version: waiting.version });
        Ok(Some(request(request_id, method, path, Some(body))))
    }

    fn path_of(&self, read: &Read) -> Result<String> {
        Ok(match read {
            Read::Mailboxes => format!("{PREFIX}/mailboxes"),
            Read::Folders { mailbox_id } => format!("{PREFIX}/mailboxes/{mailbox_id}/folders"),
            Read::Page { mailbox_id, folder_id } => {
                let cursor = self.store.next_page(mailbox_id, folder_id)?.flatten();
                let cursor = cursor.map(|cursor| format!("&cursor={}", encoded(&cursor))).unwrap_or_default();
                format!("{PREFIX}/mailboxes/{mailbox_id}/messages?folderId={folder_id}&limit={PAGE}{cursor}")
            }
            Read::Changes { mailbox_id } => {
                let since = self.store.since(mailbox_id)?.unwrap_or_default();
                format!("{PREFIX}/mailboxes/{mailbox_id}/changes?since={since}")
            }
            Read::Message { mailbox_id, message_id } => {
                format!("{PREFIX}/mailboxes/{mailbox_id}/messages/{message_id}")
            }
            Read::Conversation { mailbox_id, thread_id, folder_id } => {
                let folder = folder_id.as_ref().map(|id| format!("?folderId={id}")).unwrap_or_default();
                format!("{PREFIX}/mailboxes/{mailbox_id}/threads/{thread_id}{folder}")
            }
            Read::Search { mailbox_id, text } => {
                format!("{PREFIX}/mailboxes/{mailbox_id}/messages?q={}&limit={SEARCHED}", encoded(text))
            }
            Read::Resource { path } => path.clone(),
        })
    }

    fn want(&mut self, read: Read) {
        let is_running = self.in_flight.values().any(|work| matches!(work, Work::Read(running) if *running == read));
        if is_running {
            self.asked_again.insert(read);
        } else if !self.reads.contains(&read) {
            self.reads.push_back(read);
        }
    }

    fn want_page(&mut self, mailbox_id: &str, folder_id: &str) {
        let read = Read::Page { mailbox_id: mailbox_id.to_owned(), folder_id: folder_id.to_owned() };
        let is_running = self.in_flight.values().any(|work| matches!(work, Work::Read(running) if *running == read));
        if !is_running {
            self.want(read);
        }
    }

    fn put_back(&mut self, work: Work) {
        if let Work::Read(read) = work
            && !self.reads.contains(&read)
        {
            self.reads.push_front(read);
        }
    }

    fn wait_for(&mut self, answer: &Answer, now_ms: i64) {
        if answer.status != 0 {
            self.not_before = self.not_before.max(now_ms + pause_after(0, answer));
        }
    }

    fn note_connection(&mut self, is_online: bool) -> Vec<Event> {
        if self.is_online == is_online {
            return Vec::new();
        }

        self.is_online = is_online;
        vec![Event::ConnectionChanged { is_online }]
    }

    fn reads_in_flight(&self) -> usize {
        self.in_flight.values().filter(|work| matches!(work, Work::Read(_))).count()
    }

    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }
}

fn read<T: DeserializeOwned>(answer: &Answer) -> Result<T> {
    Ok(serde_json::from_str(&answer.body)?)
}

fn pause_after(attempts: i64, answer: &Answer) -> i64 {
    let doubled = FIRST_PAUSE_MS << attempts.clamp(0, 10);
    let asked = answer.retry_after_seconds.map_or(0, |seconds| i64::from(seconds) * 1_000);
    doubled.min(LONGEST_PAUSE_MS).max(asked)
}

fn header(name: &str, value: &str) -> Header {
    Header { name: name.to_owned(), value: value.to_owned() }
}

fn request(id: u64, method: &str, path: String, body: Option<String>) -> Request {
    let headers = if body.is_some() { vec![header("Content-Type", JSON)] } else { Vec::new() };
    Request { id, method: method.to_owned(), path, headers, body, file: None }
}
