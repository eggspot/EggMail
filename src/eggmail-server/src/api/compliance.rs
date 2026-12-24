use std::collections::HashMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use axum::routing::{delete, get};
use bytes::Bytes;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    AuditEntry, AuditQuery, HeldMessage, LegalHold, MailMessage, MailQuery, Mailbox, MailboxQuery, MailboxStatus,
};
use futures_util::stream;
use http::{HeaderValue, header};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::answers::{self, Answer, Listing, optional_id, optional_time};
use super::audited::actor_of;
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::downloads::message_file;
use super::errors::{ApiError, FieldErrors};
use super::json::Id;
use super::query::{QueryReader, parse_id};
use super::text::is_name;
use super::{Api, BASE_PATH};
use crate::audit::{AuditEvent, AuditObject};

const LONGEST_FILTER: usize = 200;
const LONGEST_NAME: usize = 200;
const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 200;
const ENTRIES_AT_ONCE: usize = 500;
const MOST_EXPORTED_ENTRIES: usize = 100_000;
const MOST_EXPORTED_MESSAGES: usize = 20_000;
const MOST_HOLDS: usize = 100;
const MOST_MAILBOXES: usize = 500;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EntryAnswer {
    id: String,
    at: String,
    tenant_id: Option<String>,
    actor_kind: &'static str,
    actor_id: Option<String>,
    actor: String,
    address: Option<String>,
    action: String,
    object_kind: String,
    object_id: Option<String>,
    object: Option<String>,
    detail: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewHold {
    name: String,
    #[serde(default)]
    mailbox_ids: Vec<Id>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct HoldAnswer {
    id: String,
    name: String,
    mailbox_ids: Vec<String>,
    created_by: String,
    created_at: String,
    released_at: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FoundMessage {
    mailbox_id: String,
    mailbox: String,
    id: String,
    received_at: String,
    from: Option<String>,
    subject: Option<String>,
    snippet: String,
    size: i64,
    attachment_count: i64,
    was_deleted: bool,
}

#[derive(Clone)]
struct Search {
    mailboxes: Vec<Mailbox>,
    query: MailQuery,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Position {
    mailbox: usize,
    is_in_held: bool,
    cursor: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/audit", get(list_entries))
        .route("/audit/export", get(export_entries))
        .route("/holds", get(list_holds).post(add_hold))
        .route("/holds/{id}", delete(release_hold))
        .route("/compliance/messages", get(find_messages))
        .route("/compliance/messages/export", get(export_messages))
        .route("/compliance/messages/{mailboxId}/{messageId}/raw", get(read_message))
}

pub fn audit_query(query: &mut QueryReader<'_>, tenant_id: Option<Uuid>) -> AuditQuery {
    AuditQuery {
        tenant_id,
        action: query.text("action", LONGEST_FILTER),
        actor: query.text("actor", LONGEST_FILTER),
        object: query.text("object", LONGEST_FILTER),
        from: query.time("from"),
        to: query.time("to"),
        limit: query.number("limit", DEFAULT_PAGE_SIZE, 1, MAX_PAGE_SIZE),
        cursor: query.cursor(),
    }
}

async fn list_entries(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    entries(&call, Some(caller.tenant.id)).await
}

pub async fn entries(call: &Call, tenant_id: Option<Uuid>) -> Answer {
    let mut query = call.query();
    let filter = audit_query(&mut query, tenant_id);
    query.check()?;
    let page = call.api.storage.config.audit_entries(&filter).await.map_err(ApiError::of_page)?;
    let items = page.items.into_iter().map(entry_answer).collect();
    answers::ok(&Listing { items, next_cursor: page.next_cursor })
}

async fn export_entries(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    let mut query = call.query();
    let mut filter = AuditQuery { limit: ENTRIES_AT_ONCE, ..audit_query(&mut query, Some(caller.tenant.id)) };
    query.check()?;
    note(&call, &caller, "audit.export", AuditObject::default(), Map::new()).await;
    let config = &call.api.storage.config;
    let mut csv = String::from("at,actor kind,actor,address,action,object kind,object id,object,detail\r\n");
    let mut written = 0;
    loop {
        let page = config.audit_entries(&filter).await.map_err(ApiError::of_page)?;
        written += page.items.len();
        for entry in &page.items {
            append_row(&mut csv, entry);
        }

        filter.cursor = page.next_cursor;
        if filter.cursor.is_none() || written >= MOST_EXPORTED_ENTRIES {
            break;
        }
    }

    file(Body::from(csv), "text/csv; charset=utf-8", "audit-log.csv")
}

fn append_row(csv: &mut String, entry: &AuditEntry) {
    let fields = [
        timestamps::iso_milliseconds(entry.at),
        entry.actor_kind.name().to_owned(),
        entry.actor_name.clone(),
        entry.address.clone().unwrap_or_default(),
        entry.action.clone(),
        entry.object_kind.clone(),
        entry.object_key.clone().unwrap_or_default(),
        entry.object_name.clone().unwrap_or_default(),
        entry.detail_json.clone(),
    ];
    let quoted: Vec<String> = fields.iter().map(|field| quoted_cell(field)).collect();
    csv.push_str(&quoted.join(","));
    csv.push_str("\r\n");
}

fn quoted_cell(text: &str) -> String {
    let is_formula = text.starts_with(['=', '+', '-', '@', '\t', '\r']);
    let guard = if is_formula { "'" } else { "" };
    format!("\"{guard}{}\"", text.replace('"', "\"\""))
}

async fn list_holds(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    let holds = call.api.storage.config.legal_holds(caller.tenant.id).await?;
    answers::ok(&Listing { items: holds.into_iter().map(hold_answer).collect(), next_cursor: None })
}

async fn add_hold(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    let request: NewHold = call.read().await?;
    let config = &call.api.storage.config;
    let mut errors = FieldErrors::default();
    let name = request.name.trim();
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
    }

    let mailbox_ids: Vec<Uuid> = request.mailbox_ids.iter().map(|id| id.0).collect();
    let known = config.mailboxes_with_ids(&mailbox_ids).await?;
    let is_own = |id: &Uuid| known.iter().any(|mailbox| mailbox.id == *id && mailbox.tenant_id == caller.tenant.id);
    if mailbox_ids.len() > MOST_MAILBOXES || !mailbox_ids.iter().all(is_own) {
        errors.add("mailboxIds", "Name mailboxes of the company, or none for all of them.");
    }

    errors.check()?;
    if config.legal_holds(caller.tenant.id).await?.len() >= MOST_HOLDS {
        return Err(ApiError::conflict(format!("At most {MOST_HOLDS} holds.")).reason("too_many_holds"));
    }

    let now = call.api.clock.now();
    let hold = LegalHold {
        id: ids::new_id_at(now),
        tenant_id: caller.tenant.id,
        name: name.to_owned(),
        mailbox_ids,
        created_by: caller.caller.name.clone(),
        created_at: now,
        released_at: None,
    };
    config.add_legal_hold(&hold).await?;
    call.api.holds.apply().await?;
    call.note_object(&hold.name);
    let location = format!("{BASE_PATH}/holds/{}", ids::compact(hold.id));
    answers::created(&location, &hold_answer(hold))
}

async fn release_hold(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    let unknown = || ApiError::not_found("Hold not found, or released already.");
    let id = call.path_id("id").ok_or_else(unknown)?;
    let config = &call.api.storage.config;
    let holds = config.legal_holds(caller.tenant.id).await?;
    if !config.release_legal_hold(caller.tenant.id, id, call.api.clock.now()).await? {
        return Err(unknown());
    }

    call.api.holds.apply().await?;
    if let Some(hold) = holds.iter().find(|hold| hold.id == id) {
        call.note_object(&hold.name);
    }

    answers::no_content()
}

async fn find_messages(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    caller.refuse_the_operator()?;
    let (search, limit, position) = search_of(&call, &caller).await?;
    let (items, next) = search.page(&call.api, position, limit).await?;
    note(&call, &caller, "compliance.search", AuditObject::default(), detail_of(&search.query)).await;
    let next_cursor = next.map(|position| position.to_cursor());
    answers::ok(&Listing { items: items.into_iter().map(|(message, _)| message).collect(), next_cursor })
}

async fn read_message(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    caller.refuse_the_operator()?;
    let unknown = || ApiError::not_found("Message not found.");
    let mailbox_id = call.path_id("mailboxId").ok_or_else(unknown)?;
    let message_id = call.path_id("messageId").ok_or_else(unknown)?;
    let mailbox = call.api.storage.config.mailbox(mailbox_id).await?;
    let mailbox = mailbox.filter(|mailbox| mailbox.tenant_id == caller.tenant.id).ok_or_else(unknown)?;
    let raw = raw_of(&call.api, mailbox_id, message_id).await?.ok_or_else(unknown)?;
    let mut detail = Map::new();
    detail.insert("messageId".to_owned(), ids::compact(message_id).into());
    let object =
        AuditObject { kind: "mailbox", key: Some(ids::compact(mailbox_id)), name: Some(mailbox.address.clone()) };
    note(&call, &caller, "compliance.read", object, detail).await;
    message_file(raw, &ids::compact(message_id))
}

async fn export_messages(call: Call) -> Answer {
    let caller = call.tenant(Scope::Compliance).await?;
    caller.refuse_the_operator()?;
    let (search, _, _) = search_of(&call, &caller).await?;
    note(&call, &caller, "compliance.export", AuditObject::default(), detail_of(&search.query)).await;
    let state = Export {
        api: Arc::clone(&call.api),
        search,
        position: Some(Position::default()),
        waiting: Vec::new(),
        written: 0,
    };
    let content = stream::unfold(state, |mut state| async move {
        let next = state.next().await?;
        Some((next, state))
    });
    file(Body::from_stream(content), "application/mbox", "messages.mbox")
}

struct Export {
    api: Arc<Api>,
    search: Search,
    position: Option<Position>,
    waiting: Vec<(Uuid, Uuid, String)>,
    written: usize,
}

impl Export {
    async fn next(&mut self) -> Option<Result<Bytes, ApiErrorText>> {
        loop {
            if self.written >= MOST_EXPORTED_MESSAGES {
                return None;
            }

            if let Some((mailbox_id, message_id, received_at)) = self.waiting.pop() {
                self.written += 1;
                match raw_of(&self.api, mailbox_id, message_id).await {
                    Ok(Some(raw)) => return Some(Ok(mbox_entry(&raw, &received_at))),
                    Ok(None) => continue,
                    Err(error) => return Some(Err(ApiErrorText(error.detail.into_owned()))),
                }
            }

            let position = self.position.take()?;
            match self.search.page(&self.api, position, MAX_PAGE_SIZE).await {
                Ok((items, next)) => {
                    let to_waiting = |(message, id): (FoundMessage, (Uuid, Uuid))| (id.0, id.1, message.received_at);
                    self.waiting = items.into_iter().map(to_waiting).rev().collect();
                    self.position = next;
                }
                Err(error) => return Some(Err(ApiErrorText(error.detail.into_owned()))),
            }
        }
    }
}

#[derive(Debug)]
struct ApiErrorText(String);

impl std::fmt::Display for ApiErrorText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ApiErrorText {}

pub fn mbox_entry(raw: &[u8], received_at: &str) -> Bytes {
    let mut entry = Vec::with_capacity(raw.len() + 80);
    entry.extend_from_slice(format!("From eggmail {received_at}\n").as_bytes());
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        let unquoted = line.iter().position(|byte| *byte != b'>').map_or(&[][..], |start| &line[start..]);
        if unquoted.starts_with(b"From ") {
            entry.push(b'>');
        }

        match line.strip_suffix(b"\r\n") {
            Some(text) => {
                entry.extend_from_slice(text);
                entry.push(b'\n');
            }
            None => entry.extend_from_slice(line),
        }
    }

    if !entry.ends_with(b"\n") {
        entry.push(b'\n');
    }

    entry.push(b'\n');
    entry.into()
}

async fn search_of(call: &Call, caller: &TenantCaller) -> Result<(Search, usize, Position), ApiError> {
    let mut query = call.query();
    let mailbox_id = query.id("mailboxId");
    let limit = query.number("limit", DEFAULT_PAGE_SIZE, 1, MAX_PAGE_SIZE);
    let cursor = query.cursor();
    let filter = MailQuery {
        text: query.text("text", LONGEST_FILTER),
        from: query.text("from", LONGEST_FILTER),
        after: query.time("after"),
        before: query.time("before"),
        has_attachment: query.flag("attachment"),
        includes_discarded: true,
        ..MailQuery::default()
    };
    query.check()?;
    let position = match cursor.as_deref() {
        None => Position::default(),
        Some(cursor) => {
            Position::of_cursor(cursor).ok_or_else(|| ApiError::invalid("cursor", "Not a valid cursor."))?
        }
    };
    let mailboxes = mailboxes_of(&call.api, caller, mailbox_id).await?;
    Ok((Search { mailboxes, query: filter }, limit, position))
}

async fn mailboxes_of(api: &Api, caller: &TenantCaller, mailbox_id: Option<Uuid>) -> Result<Vec<Mailbox>, ApiError> {
    let config = &api.storage.config;
    if let Some(id) = mailbox_id {
        let mailbox = config.mailbox(id).await?.filter(|mailbox| mailbox.tenant_id == caller.tenant.id);
        return Ok(vec![mailbox.ok_or_else(|| ApiError::invalid("mailboxId", "Not a mailbox of the company."))?]);
    }

    let mut mailboxes = Vec::new();
    for status in [None, Some(MailboxStatus::Deleted)] {
        let mut query =
            MailboxQuery { tenant_id: Some(caller.tenant.id), status, limit: MAX_PAGE_SIZE, ..MailboxQuery::default() };
        loop {
            let page = config.mailboxes(&query).await?;
            mailboxes.extend(page.items);
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                break;
            }
        }
    }

    mailboxes.sort_by_key(|mailbox| mailbox.id);
    Ok(mailboxes)
}

impl Search {
    async fn page(
        &self,
        api: &Api,
        mut position: Position,
        limit: usize,
    ) -> Result<(Vec<(FoundMessage, (Uuid, Uuid))>, Option<Position>), ApiError> {
        let mut found = Vec::new();
        while let Some(mailbox) = self.mailboxes.get(position.mailbox) {
            let query = MailQuery { limit: limit - found.len(), cursor: position.cursor.take(), ..self.query.clone() };
            let next_cursor = if position.is_in_held {
                let page = api.storage.mail.held_messages(mailbox.id, &query).await.map_err(ApiError::of_page)?;
                found.extend(
                    page.items.into_iter().map(|message| (held_message(mailbox, &message), (mailbox.id, message.id))),
                );
                page.next_cursor
            } else {
                let page = api.storage.mail.search(mailbox.id, &query).await.map_err(ApiError::of_page)?;
                found.extend(
                    page.items.into_iter().map(|message| (kept_message(mailbox, &message), (mailbox.id, message.id))),
                );
                page.next_cursor
            };
            position = match next_cursor {
                Some(cursor) => Position { cursor: Some(cursor), ..position },
                None if !position.is_in_held => Position { is_in_held: true, cursor: None, ..position },
                None => Position { mailbox: position.mailbox + 1, ..Position::default() },
            };
            if found.len() >= limit {
                let has_more = position.mailbox < self.mailboxes.len();
                return Ok((found, has_more.then_some(position)));
            }
        }

        Ok((found, None))
    }
}

impl Position {
    fn to_cursor(&self) -> String {
        format!("{}.{}.{}", self.mailbox, u8::from(self.is_in_held), self.cursor.as_deref().unwrap_or_default())
    }

    fn of_cursor(cursor: &str) -> Option<Self> {
        let mut parts = cursor.splitn(3, '.');
        let mailbox = parts.next()?.parse().ok()?;
        let is_in_held = parts.next()? == "1";
        let cursor = Some(parts.next()?).filter(|cursor| !cursor.is_empty()).map(str::to_owned);
        Some(Self { mailbox, is_in_held, cursor })
    }
}

async fn raw_of(api: &Api, mailbox_id: Uuid, message_id: Uuid) -> Result<Option<Bytes>, ApiError> {
    let mail = &api.storage.mail;
    let body = match mail.body(mailbox_id, message_id).await? {
        Some(body) => Some(body),
        None => mail.held_body(mailbox_id, message_id).await?,
    };
    match body {
        Some(body) => Ok(Some(api.bodies.read(body.content).await?)),
        None => Ok(None),
    }
}

fn kept_message(mailbox: &Mailbox, message: &MailMessage) -> FoundMessage {
    FoundMessage {
        mailbox_id: ids::compact(mailbox.id),
        mailbox: mailbox.address.clone(),
        id: ids::compact(message.id),
        received_at: timestamps::iso_milliseconds(message.received_at),
        from: message.from_address.clone(),
        subject: message.subject.clone(),
        snippet: message.snippet.clone(),
        size: message.size,
        attachment_count: message.attachment_count,
        was_deleted: false,
    }
}

fn held_message(mailbox: &Mailbox, message: &HeldMessage) -> FoundMessage {
    FoundMessage {
        mailbox_id: ids::compact(mailbox.id),
        mailbox: mailbox.address.clone(),
        id: ids::compact(message.id),
        received_at: timestamps::iso_milliseconds(message.received_at),
        from: message.from_address.clone(),
        subject: message.subject.clone(),
        snippet: message.snippet.clone(),
        size: message.size,
        attachment_count: message.attachment_count,
        was_deleted: true,
    }
}

fn detail_of(query: &MailQuery) -> Map<String, Value> {
    let named: HashMap<&str, Option<String>> = HashMap::from([
        ("text", query.text.clone()),
        ("from", query.from.clone()),
        ("after", optional_time(query.after)),
        ("before", optional_time(query.before)),
    ]);
    named.into_iter().filter_map(|(name, value)| Some((name.to_owned(), value?.into()))).collect()
}

async fn note(call: &Call, caller: &TenantCaller, action: &str, object: AuditObject, detail: Map<String, Value>) {
    let event = AuditEvent {
        tenant_id: Some(caller.tenant.id),
        actor: actor_of(&caller.caller, call.client.address),
        action: action.to_owned(),
        object,
        detail,
    };
    call.api.audit.record(event).await;
}

fn file(content: Body, content_type: &'static str, name: &str) -> Answer {
    let mut response = Response::new(content);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    let disposition = format!("attachment; filename=\"{name}\"");
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::try_from(disposition).map_err(ApiError::failed)?);
    Ok(response)
}

fn entry_answer(entry: AuditEntry) -> EntryAnswer {
    EntryAnswer {
        id: ids::compact(entry.id),
        at: timestamps::iso_milliseconds(entry.at),
        tenant_id: optional_id(entry.tenant_id),
        actor_kind: entry.actor_kind.name(),
        actor_id: optional_id(entry.actor_id),
        actor: entry.actor_name,
        address: entry.address,
        action: entry.action,
        object_kind: entry.object_kind,
        object_id: entry.object_key,
        object: entry.object_name,
        detail: serde_json::from_str(&entry.detail_json).unwrap_or_default(),
    }
}

fn hold_answer(hold: LegalHold) -> HoldAnswer {
    HoldAnswer {
        id: ids::compact(hold.id),
        name: hold.name,
        mailbox_ids: hold.mailbox_ids.into_iter().map(ids::compact).collect(),
        created_by: hold.created_by,
        created_at: timestamps::iso_milliseconds(hold.created_at),
        released_at: optional_time(hold.released_at),
    }
}

pub fn parse_ids(texts: &[String]) -> Option<Vec<Uuid>> {
    texts.iter().map(|text| parse_id(text)).collect()
}

#[cfg(test)]
mod tests;
