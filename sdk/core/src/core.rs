use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::changes::Change;
use crate::engine::Engine;
use crate::error::Result;
use crate::exchange::{Announced, Answer, Event, Listing, Request};
use crate::model::{ConversationPage, Folder, ListFilter, Mailbox, Message, MessageSummary, SearchResults};
use crate::outgoing::{Composition, Outgoing, OutgoingState};
use crate::personal::{self, Calendar, CalendarEntry, CalendarEvent, Colleague, ContactCard};
use crate::store::Store;

const FOUND_HERE: u32 = 50;

#[derive(uniffi::Object)]
pub struct MailCore {
    engine: Mutex<Engine>,
}

impl MailCore {
    fn engine(&self) -> MutexGuard<'_, Engine> {
        self.engine.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn open_list<T: DeserializeOwned>(&self, path: &str) -> Result<Option<Vec<T>>> {
        let known = self.engine().open_resource(path)?;
        Ok(known.map(|json| serde_json::from_str::<Listing<T>>(&json)).transpose()?.map(|listing| listing.items))
    }

    fn known_list<T: DeserializeOwned>(&self, path: &str) -> Result<Option<Vec<T>>> {
        let known = self.engine().store().resource(path)?;
        Ok(known.map(|json| serde_json::from_str::<Listing<T>>(&json)).transpose()?.map(|listing| listing.items))
    }
}

#[uniffi::export]
impl MailCore {
    #[uniffi::constructor]
    pub fn open(path: String) -> Result<Arc<Self>> {
        Ok(Arc::new(Self { engine: Mutex::new(Engine::new(Store::open(&path)?)) }))
    }

    pub fn forget_everything(&self) -> Result<()> {
        self.engine().store().forget_everything()
    }

    pub fn take_requests(&self, now_ms: i64) -> Result<Vec<Request>> {
        self.engine().take_requests(now_ms)
    }

    pub fn finish_request(&self, id: u64, answer: Answer, now_ms: i64) -> Result<Vec<Event>> {
        self.engine().finish(id, &answer, now_ms)
    }

    pub fn next_look(&self, now_ms: i64) -> Result<Option<i64>> {
        self.engine().next_look(now_ms)
    }

    pub fn set_online(&self, is_online: bool) -> Vec<Event> {
        self.engine().set_online(is_online)
    }

    pub fn is_online(&self) -> bool {
        self.engine().is_online()
    }

    pub fn token_renewed(&self) {
        self.engine().token_renewed();
    }

    pub fn refresh(&self) {
        self.engine().refresh();
    }

    pub fn follow_mailboxes(&self, announced: Vec<Announced>) -> Result<()> {
        self.engine().follow(&announced)
    }

    pub fn follow_changes(&self, announced: Vec<Announced>) -> Result<()> {
        self.engine().follow_some(&announced)
    }

    pub fn mailboxes(&self) -> Result<Vec<Mailbox>> {
        self.engine().store().mailboxes()
    }

    pub fn folders(&self, mailbox_id: String) -> Result<Vec<Folder>> {
        self.engine().store().folders(&mailbox_id)
    }

    pub fn open_folder(&self, mailbox_id: String, folder_id: String) -> Result<()> {
        self.engine().open_folder(&mailbox_id, &folder_id)
    }

    pub fn load_older(&self, mailbox_id: String, folder_id: String) -> Result<()> {
        self.engine().load_older(&mailbox_id, &folder_id)
    }

    pub fn conversations(
        &self,
        mailbox_id: String,
        folder_id: String,
        filter: ListFilter,
        limit: u32,
    ) -> Result<ConversationPage> {
        self.engine().store().conversations(&mailbox_id, &folder_id, filter, limit)
    }

    pub fn open_conversation(
        &self,
        mailbox_id: String,
        thread_id: String,
        folder_id: Option<String>,
    ) -> Result<Vec<MessageSummary>> {
        let mut engine = self.engine();
        engine.open_conversation(&mailbox_id, &thread_id, folder_id.as_deref());
        engine.store().messages_of(&mailbox_id, &thread_id, folder_id.as_deref())
    }

    pub fn messages_of(
        &self,
        mailbox_id: String,
        thread_id: String,
        folder_id: Option<String>,
    ) -> Result<Vec<MessageSummary>> {
        self.engine().store().messages_of(&mailbox_id, &thread_id, folder_id.as_deref())
    }

    pub fn open_message(&self, mailbox_id: String, message_id: String, now_ms: i64) -> Result<Option<Message>> {
        self.engine().open_message(&mailbox_id, &message_id, now_ms)
    }

    pub fn search(&self, mailbox_id: String, text: String) -> Result<SearchResults> {
        let mut engine = self.engine();
        engine.search(&mailbox_id, &text);
        let messages = engine.store().find(&mailbox_id, &text, FOUND_HERE)?;
        Ok(SearchResults { messages, is_from_server: false })
    }

    pub fn search_results(&self, mailbox_id: String, text: String) -> Result<SearchResults> {
        let engine = self.engine();
        if let Some(found) = engine.found(&mailbox_id, &text) {
            return Ok(SearchResults { messages: found.clone(), is_from_server: true });
        }

        let messages = engine.store().find(&mailbox_id, &text, FOUND_HERE)?;
        Ok(SearchResults { messages, is_from_server: false })
    }

    pub fn change(&self, mailbox_id: String, change: Change, leaves_at_ms: i64) -> Result<i64> {
        self.engine().store().add_change(&mailbox_id, &change, leaves_at_ms)
    }

    pub fn undo_change(&self, mailbox_id: String, change_id: i64) -> Result<bool> {
        self.engine().undo_change(&mailbox_id, change_id)
    }

    pub fn new_outgoing_id(&self) -> String {
        Uuid::new_v4().simple().to_string()
    }

    pub fn save_draft(&self, id: String, mailbox_id: String, composition: Composition, now_ms: i64) -> Result<()> {
        self.engine().store().set_outgoing(&id, &mailbox_id, &composition, OutgoingState::Editing, now_ms)
    }

    pub fn adopt_draft(
        &self,
        id: String,
        mailbox_id: String,
        draft_id: String,
        composition: Composition,
        now_ms: i64,
    ) -> Result<()> {
        let engine = self.engine();
        engine.store().set_outgoing(&id, &mailbox_id, &composition, OutgoingState::Editing, now_ms)?;
        engine.store().adopt_draft(&id, &draft_id)
    }

    pub fn send(&self, id: String, mailbox_id: String, composition: Composition, leaves_at_ms: i64) -> Result<()> {
        self.engine().store().set_outgoing(&id, &mailbox_id, &composition, OutgoingState::Waiting, leaves_at_ms)
    }

    pub fn take_back(&self, id: String, now_ms: i64) -> Result<Option<Outgoing>> {
        self.engine().take_back(&id, now_ms)
    }

    pub fn forget_outgoing(&self, id: String) -> Result<()> {
        self.engine().store().forget_outgoing(&id)
    }

    pub fn outgoing(&self, mailbox_id: String) -> Result<Vec<Outgoing>> {
        self.engine().store().outgoing(&mailbox_id)
    }

    pub fn refresh_personal(&self, from: String, to: String) -> Result<()> {
        self.open_list::<Calendar>(personal::CALENDARS)?;
        self.open_list::<CalendarEntry>(&personal::path_of_entries(&from, &to))?;
        Ok(())
    }

    pub fn calendars(&self) -> Result<Option<Vec<Calendar>>> {
        self.known_list(personal::CALENDARS)
    }

    pub fn calendar_entries(&self, from: String, to: String) -> Result<Option<Vec<CalendarEntry>>> {
        self.known_list(&personal::path_of_entries(&from, &to))
    }

    pub fn open_event(&self, event_id: String, occurrence: Option<String>) -> Result<Option<CalendarEvent>> {
        let path = personal::path_of_opened_event(&event_id, occurrence.as_deref());
        let known = self.engine().open_resource(&path)?;
        Ok(known.map(|json| serde_json::from_str(&json)).transpose()?)
    }

    pub fn event(&self, event_id: String, occurrence: Option<String>) -> Result<Option<CalendarEvent>> {
        let path = personal::path_of_opened_event(&event_id, occurrence.as_deref());
        let known = self.engine().store().resource(&path)?;
        Ok(known.map(|json| serde_json::from_str(&json)).transpose()?)
    }

    pub fn refresh_contacts(&self) -> Result<()> {
        self.open_list::<ContactCard>(personal::CONTACTS)?;
        self.open_list::<Colleague>(personal::DIRECTORY)?;
        Ok(())
    }

    pub fn contacts(&self) -> Result<Option<Vec<ContactCard>>> {
        self.known_list(personal::CONTACTS)
    }

    pub fn colleagues(&self) -> Result<Option<Vec<Colleague>>> {
        self.known_list(personal::DIRECTORY)
    }

    pub fn open_resource(&self, path: String) -> Result<Option<String>> {
        self.engine().open_resource(&path)
    }

    pub fn resource(&self, path: String) -> Result<Option<String>> {
        self.engine().store().resource(&path)
    }

    pub fn call(&self, method: String, path: String, body: Option<String>) -> u64 {
        self.engine().call(&method, &path, body)
    }
}
