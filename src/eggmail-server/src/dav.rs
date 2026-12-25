pub mod place;
pub mod properties;
pub mod sign_in;

use std::sync::Arc;

use aws_lc_rs::digest::{SHA256, digest};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::response::Response;
use axum::routing::any;
use bytes::Bytes;
use eggmail_calendar::free_busy::{busy_periods, to_component};
use eggmail_calendar::{CalendarObject, Card};
use eggmail_core::hex;
use eggmail_core::log::LogLevel;
use eggmail_dav::answer::failed_condition;
use eggmail_dav::{
    APPLE_CALENDAR, CALDAV, CARDDAV, DAV, DavError, Entry, MultiStatus, Name, PropertyChange, PropertyRequest, Report,
    TextFilter, TimeRange,
};
use eggmail_storage::StorageError;
use eggmail_storage::records::{
    Collection, CollectionAccess, CollectionItem, CollectionKind, DirectoryEntry, ItemCondition, VisibleCollection,
};
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use self::place::{COMPANY, Place, address_of_collection, address_of_item};
use self::properties::{
    DirectoryBook, ON_REQUEST, SYNC_TOKEN_START, color_near, properties_of_book, properties_of_collection,
    properties_of_home, properties_of_item, properties_of_principal, properties_of_root,
};
use self::sign_in::{DavPerson, sign_in};
use crate::api::Api;
use crate::error::ServerError;
use crate::personal_collections::{ItemRefusal, LONGEST_ITEM, MOST_COLLECTIONS, is_hidden, is_private};

const LOG_SOURCE: &str = "dav";
const LARGEST_BODY: usize = 2 * 1024 * 1024;
const MOST_IN_DIRECTORY: usize = 500;
const MOST_INSTANCES: usize = 1;
const DIGEST_BYTES: usize = 8;
const OFFERED: HeaderValue =
    HeaderValue::from_static("1, 3, access-control, extended-mkcol, calendar-access, addressbook");
const ALLOWED: HeaderValue =
    HeaderValue::from_static("OPTIONS, GET, HEAD, PUT, DELETE, PROPFIND, PROPPATCH, REPORT, MKCOL, MKCALENDAR");
const XML: HeaderValue = HeaderValue::from_static("application/xml; charset=utf-8");
const CALENDAR_TYPE: &str = "text/calendar; charset=utf-8; component=vevent";
const CARD_TYPE: &str = "text/vcard; charset=utf-8";

pub enum DavFailure {
    Answered(Box<Response>),
    Failed(ServerError),
}

type Outcome = Result<Response, DavFailure>;

impl From<Response> for DavFailure {
    fn from(response: Response) -> Self {
        Self::Answered(Box::new(response))
    }
}

impl From<ServerError> for DavFailure {
    fn from(error: ServerError) -> Self {
        Self::Failed(error)
    }
}

impl From<StorageError> for DavFailure {
    fn from(error: StorageError) -> Self {
        Self::Failed(error.into())
    }
}

impl From<DavError> for DavFailure {
    fn from(error: DavError) -> Self {
        plain(StatusCode::BAD_REQUEST, &format!("{error}.")).into()
    }
}

struct Visit {
    api: Arc<Api>,
    person: DavPerson,
    headers: HeaderMap,
    body: Bytes,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/dav", any(answer))
        .route("/dav/", any(answer))
        .route("/dav/{*path}", any(answer))
        .route("/.well-known/caldav", any(redirect))
        .route("/.well-known/carddav", any(redirect))
}

async fn redirect() -> Response {
    let mut response = status(StatusCode::MOVED_PERMANENTLY);
    response.headers_mut().insert(header::LOCATION, HeaderValue::from_static("/dav/"));
    response
}

async fn answer(State(api): State<Arc<Api>>, request: Request) -> Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let log = Arc::clone(&api.log);
    let mut response = match visit(api, request).await {
        Ok(response) => response,
        Err(DavFailure::Answered(response)) => *response,
        Err(DavFailure::Failed(error)) => {
            let path = path.replace(char::is_control, "?");
            log.write(LogLevel::Error, LOG_SOURCE, &format!("{method} {path} failed"), Some(&error));
            let mut response = status(StatusCode::SERVICE_UNAVAILABLE);
            response.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("30"));
            response
        }
    };
    response.headers_mut().insert("dav", OFFERED);
    response
}

async fn visit(api: Arc<Api>, request: Request) -> Outcome {
    if request.method() == Method::OPTIONS {
        let mut response = status(StatusCode::OK);
        response.headers_mut().insert(header::ALLOW, ALLOWED);
        return Ok(response);
    }

    let (parts, body) = request.into_parts();
    let person = sign_in(&api, &parts).await?;
    let place = Place::of(parts.uri.path()).ok_or_else(|| status(StatusCode::NOT_FOUND))?;
    if place.owner().is_some_and(|owner| !owner.eq_ignore_ascii_case(&person.address)) {
        return Err(status(StatusCode::FORBIDDEN).into());
    }

    let body = to_bytes(body, LARGEST_BODY).await.map_err(|_| status(StatusCode::PAYLOAD_TOO_LARGE))?;
    let visit = Visit { api, person, headers: parts.headers, body };
    let changes = matches!(parts.method.as_str(), "PUT" | "DELETE" | "PROPPATCH" | "MKCOL" | "MKCALENDAR");
    if changes && !visit.api.mail_gate.is_open() {
        return Err(status(StatusCode::SERVICE_UNAVAILABLE).into());
    }

    match parts.method.as_str() {
        "PROPFIND" => visit.find_properties(&place).await,
        "REPORT" => visit.report(&place).await,
        "GET" | "HEAD" => visit.read(&place).await,
        "PUT" => visit.put(&place).await,
        "DELETE" => visit.delete(&place).await,
        "PROPPATCH" => visit.change_properties(&place).await,
        "MKCOL" | "MKCALENDAR" => visit.make(&place, parts.method.as_str() == "MKCALENDAR").await,
        _ => {
            let mut response = status(StatusCode::METHOD_NOT_ALLOWED);
            response.headers_mut().insert(header::ALLOW, ALLOWED);
            Ok(response)
        }
    }
}

impl Visit {
    fn address(&self) -> &str {
        &self.person.address
    }

    async fn find_properties(&self, place: &Place) -> Outcome {
        let request = PropertyRequest::parse(&self.body)?;
        let goes_inside = self.headers.get("depth").is_none_or(|depth| depth != "0");
        let address = self.address();
        let entry = |place: &str, properties| Entry::answering(place, &request, properties, &ON_REQUEST);
        let mut entries = Vec::new();
        match place {
            Place::Root => entries.push(entry("/dav/", properties_of_root(address))),
            Place::Principal { .. } => {
                let shown = place::address_of_principal(address);
                entries.push(entry(&shown, properties_of_principal(address, &self.person.name)));
            }
            Place::Home { kind, .. } => {
                let shown = place::address_of_home(*kind, address);
                entries.push(entry(&shown, properties_of_home(address)));
                if goes_inside {
                    for collection in self.api.collections.visible(self.person.user_id, *kind).await? {
                        let id = collection.collection.id.simple().to_string();
                        let shown = address_of_collection(*kind, address, &id);
                        let named = self.with_owner(collection).await?;
                        entries.push(entry(&shown, properties_of_collection(address, &named)));
                    }

                    if *kind == CollectionKind::Contacts {
                        let book = self.directory().await?;
                        let shown = address_of_collection(*kind, address, COMPANY);
                        entries.push(entry(&shown, properties_of_book(address, &book)));
                    }
                }
            }
            Place::Collection { kind, id, .. } if id == COMPANY && *kind == CollectionKind::Contacts => {
                let book = self.directory().await?;
                let shown = address_of_collection(*kind, address, COMPANY);
                entries.push(entry(&shown, properties_of_book(address, &book)));
                if goes_inside {
                    entries.extend(book.cards.iter().map(|card| {
                        let shown = address_of_item(*kind, address, COMPANY, &card.name);
                        entry(&shown, properties_of_item(*kind, card))
                    }));
                }
            }
            Place::Collection { kind, id, .. } => {
                let collection = self.with_owner(self.collection(*kind, id).await?).await?;
                let shown = address_of_collection(*kind, address, id);
                entries.push(entry(&shown, properties_of_collection(address, &collection)));
                if goes_inside {
                    let mut items = self.api.storage.config.collection_items(collection.collection.id).await?;
                    items.retain(|item| !is_hidden(item, collection.access));
                    entries.extend(items.iter().map(|item| {
                        entry(&address_of_item(*kind, address, id, &item.name), properties_of_item(*kind, item))
                    }));
                }
            }
            Place::Item { kind, id, name, .. } => {
                let item = self.item(*kind, id, name).await?;
                let shown = address_of_item(*kind, address, id, name);
                entries.push(entry(&shown, properties_of_item(*kind, &item)));
            }
        }

        Ok(multi_status(&MultiStatus { entries, sync_token: None }))
    }

    async fn report(&self, place: &Place) -> Outcome {
        let report = Report::parse(&self.body)?;
        let Place::Collection { kind, id, .. } = place else {
            return Err(unsupported_report().into());
        };
        let is_company = id == COMPANY && *kind == CollectionKind::Contacts;
        let (collection, access, items) = if is_company {
            (None, CollectionAccess::Read, self.directory().await?.cards)
        } else {
            let VisibleCollection { collection, access } = self.collection(*kind, id).await?;
            (Some(collection), access, Vec::new())
        };
        let shown = |name: &str| address_of_item(*kind, self.address(), id, name);
        let entry = |item: &CollectionItem, properties: &PropertyRequest| {
            Entry::answering(&shown(&item.name), properties, properties_of_item(*kind, item), &ON_REQUEST)
        };
        let config = &self.api.storage.config;
        match (report, kind) {
            (Report::Changes { properties, token }, _) => {
                let collection = collection.ok_or_else(unsupported_report)?;
                let since = match &token {
                    None => 0,
                    Some(token) => since_token(token, collection.id).ok_or_else(invalid_token)?,
                };
                let changes = config.collection_changes(collection.id, since).await?.ok_or_else(invalid_token)?;
                let (hidden, changed): (Vec<_>, Vec<_>) =
                    changes.changed.into_iter().partition(|item| is_hidden(item, access));
                let mut entries: Vec<Entry> = changed.iter().map(|item| entry(item, &properties)).collect();
                entries.extend(hidden.iter().filter(|_| since > 0).map(|item| Entry::missing(&shown(&item.name))));
                entries.extend(changes.removed.iter().map(|name| Entry::missing(&shown(name))));
                let sync_token = Some(format!("{SYNC_TOKEN_START}{}:{}", collection.id.simple(), changes.latest));
                Ok(multi_status(&MultiStatus { entries, sync_token }))
            }
            (
                Report::CalendarMultiget { properties, addresses } | Report::ContactMultiget { properties, addresses },
                _,
            ) => {
                let mut entries = Vec::with_capacity(addresses.len());
                for address in addresses {
                    let name = match Place::of(place::path_in(&address)) {
                        Some(Place::Item { name, id: own, .. }) if own == *id => name,
                        _ => {
                            entries.push(Entry::missing(&address));
                            continue;
                        }
                    };
                    let item = match &collection {
                        Some(collection) => {
                            let item = config.collection_item(collection.id, &name).await?;
                            item.filter(|item| !is_hidden(item, access))
                        }
                        None => items.iter().find(|item| item.name == name).cloned(),
                    };
                    entries.push(item.map_or_else(|| Entry::missing(&address), |item| entry(&item, &properties)));
                }

                Ok(multi_status(&MultiStatus { entries, sync_token: None }))
            }
            (Report::CalendarQuery { properties, component, range }, CollectionKind::Calendar) => {
                let collection = collection.ok_or_else(unsupported_report)?;
                let asks_events = component.as_deref().is_none_or(|component| component == "VEVENT");
                let mut found = if asks_events { self.events_in(&collection, range).await? } else { Vec::new() };
                found.retain(|item| !is_hidden(item, access));
                let entries = found.iter().map(|item| entry(item, &properties)).collect();
                Ok(multi_status(&MultiStatus { entries, sync_token: None }))
            }
            (Report::ContactQuery { properties, filters, needs_all, limit }, CollectionKind::Contacts) => {
                let items = match &collection {
                    Some(collection) => config.collection_items(collection.id).await?,
                    None => items,
                };
                let found = items.iter().filter(|item| fits(item, &filters, needs_all));
                let entries = found.take(limit.unwrap_or(usize::MAX)).map(|item| entry(item, &properties)).collect();
                Ok(multi_status(&MultiStatus { entries, sync_token: None }))
            }
            (Report::FreeBusy { range }, CollectionKind::Calendar) => {
                let collection = collection.ok_or_else(unsupported_report)?;
                let (from, to) = bounds_of(range);
                let items = self.events_in(&collection, range).await?;
                let objects: Vec<CalendarObject> =
                    items.iter().filter_map(|item| CalendarObject::parse(&item.content).ok()).collect();
                let busy = to_component(&busy_periods(&objects, from, to), from, to, self.api.clock.now());
                Ok(file(StatusCode::OK, "text/calendar; charset=utf-8", None, busy.to_text().into()))
            }
            _ => Err(unsupported_report().into()),
        }
    }

    async fn events_in(&self, collection: &Collection, range: TimeRange) -> Result<Vec<CollectionItem>, DavFailure> {
        let config = &self.api.storage.config;
        if range.is_open() {
            return Ok(config.collection_items(collection.id).await?);
        }

        let (from, to) = bounds_of(range);
        let mut items = config.items_between(&[collection.id], from, to).await?;
        items.retain(|item| {
            CalendarObject::parse(&item.content)
                .is_ok_and(|object| !object.instances(from, to, MOST_INSTANCES).is_empty())
        });
        Ok(items)
    }

    async fn read(&self, place: &Place) -> Outcome {
        let Place::Item { kind, id, name, .. } = place else {
            return Ok(plain(
                StatusCode::OK,
                "Calendars and contacts of EggMail. Open this address in a calendar app.",
            ));
        };
        let item = self.item(*kind, id, name).await?;
        let tag = properties::tag_of(&item);
        if self.headers.get(header::IF_NONE_MATCH).is_some_and(|known| *known == *tag) {
            return Ok(status(StatusCode::NOT_MODIFIED));
        }

        Ok(file(StatusCode::OK, type_of(*kind), Some(&tag), item.content.into()))
    }

    async fn put(&self, place: &Place) -> Outcome {
        let Place::Item { kind, id, name, .. } = place else {
            return Err(status(StatusCode::METHOD_NOT_ALLOWED).into());
        };
        let VisibleCollection { collection, access } = self.collection(*kind, id).await?;
        if self.body.len() > LONGEST_ITEM {
            return Err(status(StatusCode::PAYLOAD_TOO_LARGE).into());
        }

        let text = std::str::from_utf8(&self.body).map_err(|_| status(StatusCode::BAD_REQUEST))?;
        let known = self.api.storage.config.collection_item(collection.id, name).await?;
        self.check_change(access, known.as_ref())?;
        let is_known = known.is_some();
        let condition = self.condition()?;
        let saved = self.api.collections.save_text(&collection, name, text, condition).await?;
        let item = saved.map_err(|refusal| refusal_answer(refusal, *kind))?;
        let mut response = status(if is_known { StatusCode::NO_CONTENT } else { StatusCode::CREATED });
        if item.content == text {
            insert_tag(&mut response, &properties::tag_of(&item));
        }

        Ok(response)
    }

    async fn delete(&self, place: &Place) -> Outcome {
        let config = &self.api.storage.config;
        match place {
            Place::Item { kind, id, name, .. } => {
                let VisibleCollection { collection, access } = self.collection(*kind, id).await?;
                let known = config.collection_item(collection.id, name).await?;
                self.check_change(access, known.as_ref())?;
                let condition = self.condition()?;
                match config.delete_item(collection.id, name, condition, self.api.clock.now()).await? {
                    Some(true) => Ok(status(StatusCode::NO_CONTENT)),
                    Some(false) => Ok(status(StatusCode::PRECONDITION_FAILED)),
                    None => Ok(status(StatusCode::NOT_FOUND)),
                }
            }
            Place::Collection { kind, id, .. } => {
                let VisibleCollection { collection, access } = self.collection(*kind, id).await?;
                if access.is_own() {
                    config.delete_collection(self.person.user_id, collection.id).await?;
                } else {
                    config.leave_collection(collection.id, self.person.user_id).await?;
                }

                Ok(status(StatusCode::NO_CONTENT))
            }
            _ => Err(status(StatusCode::FORBIDDEN).into()),
        }
    }

    async fn change_properties(&self, place: &Place) -> Outcome {
        let change = PropertyChange::parse(&self.body)?;
        let Place::Collection { kind, id, .. } = place else {
            return Err(status(StatusCode::FORBIDDEN).into());
        };
        let VisibleCollection { mut collection, access } = self.collection(*kind, id).await?;
        if !access.is_own() {
            return Err(status(StatusCode::FORBIDDEN).into());
        }

        let name = change.text_of(DAV, "displayname").filter(|name| !name.is_empty());
        let color = change.text_of(APPLE_CALENDAR, "calendar-color").map(color_near);
        if let Some(name) = name {
            collection.name = shortened(name);
        }

        collection.color = color.map(str::to_owned).or(collection.color);
        self.api.storage.config.set_collection(&collection).await?;
        let can_change = |name: &Name| name.is(DAV, "displayname") || name.is(APPLE_CALENDAR, "calendar-color");
        let (done, refused): (Vec<Name>, Vec<Name>) = change.names().cloned().partition(can_change);
        let entry = Entry {
            found: done.into_iter().map(eggmail_dav::Element::named).collect(),
            refused,
            is_missing: false,
            ..Entry::missing(&address_of_collection(*kind, self.address(), id))
        };
        Ok(multi_status(&MultiStatus { entries: vec![entry], sync_token: None }))
    }

    async fn make(&self, place: &Place, is_calendar: bool) -> Outcome {
        let change = PropertyChange::parse(&self.body)?;
        let Place::Collection { kind, id, .. } = place else {
            return Err(status(StatusCode::FORBIDDEN).into());
        };
        let Ok(id) = Uuid::try_parse(id) else {
            return Err(plain(StatusCode::FORBIDDEN, "The address of a new calendar must end with a UUID.").into());
        };
        let (config, user_id) = (&self.api.storage.config, self.person.user_id);
        let is_wrong_kind = is_calendar && *kind != CollectionKind::Calendar;
        if is_wrong_kind || config.collection(user_id, id).await?.is_some() {
            return Err(status(StatusCode::METHOD_NOT_ALLOWED).into());
        }

        if self.api.collections.all(user_id, *kind).await?.len() >= MOST_COLLECTIONS {
            return Err(status(StatusCode::INSUFFICIENT_STORAGE).into());
        }

        let name = change.text_of(DAV, "displayname").filter(|name| !name.is_empty());
        let color = change.text_of(APPLE_CALENDAR, "calendar-color").map(color_near);
        let collection = Collection {
            id,
            user_id,
            kind: *kind,
            name: shortened(name.unwrap_or(crate::personal_collections::default_name(*kind))),
            color: color.map(str::to_owned),
            change_sequence: 0,
            created_at: self.api.clock.now(),
        };
        match config.set_collection(&collection).await {
            Ok(()) => Ok(status(StatusCode::CREATED)),
            Err(error) if error.is_conflict() => Err(status(StatusCode::FORBIDDEN).into()),
            Err(error) => Err(error.into()),
        }
    }

    async fn with_owner(&self, visible: VisibleCollection) -> Result<VisibleCollection, DavFailure> {
        if visible.access.is_own() {
            return Ok(visible);
        }

        let owner = self.api.storage.config.dashboard_user(visible.collection.user_id).await?;
        let owner = owner.map(|owner| owner.display_name.unwrap_or(owner.user_name)).unwrap_or_default();
        let name = format!("{} ({owner})", visible.collection.name);
        Ok(VisibleCollection { collection: Collection { name, ..visible.collection }, access: visible.access })
    }

    fn check_change(&self, access: CollectionAccess, known: Option<&CollectionItem>) -> Result<(), DavFailure> {
        if access.is_own() {
            return Ok(());
        }

        let is_closed = known.and_then(|item| CalendarObject::parse(&item.content).ok()).is_some_and(|object| {
            let event = object.main();
            let is_mine = event.organizer.as_ref().is_some_and(|organizer| organizer.is(self.address()));
            is_private(&object) || (!event.attendees.is_empty() && !is_mine)
        });
        if access.may_write() && !is_closed { Ok(()) } else { Err(status(StatusCode::FORBIDDEN).into()) }
    }

    async fn collection(&self, kind: CollectionKind, id: &str) -> Result<VisibleCollection, DavFailure> {
        if id == COMPANY {
            return Err(status(StatusCode::FORBIDDEN).into());
        }

        let missing = || status(StatusCode::NOT_FOUND);
        let id = Uuid::try_parse(id).map_err(|_| missing())?;
        let visible = self.api.storage.config.visible_collection(self.person.user_id, id).await?;
        Ok(visible.filter(|visible| visible.collection.kind == kind).ok_or_else(missing)?)
    }

    async fn item(&self, kind: CollectionKind, id: &str, name: &str) -> Result<CollectionItem, DavFailure> {
        let missing = || status(StatusCode::NOT_FOUND);
        if id == COMPANY && kind == CollectionKind::Contacts {
            let book = self.directory().await?;
            return Ok(book.cards.into_iter().find(|card| card.name == name).ok_or_else(missing)?);
        }

        let VisibleCollection { collection, access } = self.collection(kind, id).await?;
        let item = self.api.storage.config.collection_item(collection.id, name).await?;
        Ok(item.filter(|item| !is_hidden(item, access)).ok_or_else(missing)?)
    }

    async fn directory(&self) -> Result<DirectoryBook, DavFailure> {
        let entries = self.api.storage.config.directory(self.person.tenant_id, "", MOST_IN_DIRECTORY).await?;
        let cards: Vec<CollectionItem> = entries.iter().map(card_of).collect();
        let contents: Vec<&str> = cards.iter().map(|card| card.content.as_str()).collect();
        Ok(DirectoryBook { name: self.person.company.clone(), tag: short_digest(&contents.concat()), cards })
    }

    fn condition(&self) -> Result<ItemCondition, DavFailure> {
        if let Some(known) = self.headers.get(header::IF_MATCH) {
            let sequence = known.to_str().ok().and_then(|tag| tag.trim().trim_matches('"').parse().ok());
            let sequence = sequence.ok_or_else(|| status(StatusCode::PRECONDITION_FAILED))?;
            return Ok(ItemCondition::IfUnchanged(sequence));
        }

        let must_be_new = self.headers.get(header::IF_NONE_MATCH).is_some_and(|known| known == "*");
        Ok(if must_be_new { ItemCondition::IfNew } else { ItemCondition::Always })
    }
}

fn card_of(entry: &DirectoryEntry) -> CollectionItem {
    let email = eggmail_calendar::CardEntry { value: entry.address.clone(), kind: Some("work".to_owned()) };
    let card =
        Card { uid: entry.address.clone(), full_name: entry.name.clone(), emails: vec![email], ..Card::default() };
    let content = card.to_component().to_text();
    CollectionItem {
        collection_id: Uuid::nil(),
        id: Uuid::nil(),
        name: format!("{}.vcf", entry.address),
        uid: entry.address.clone(),
        starts_at: None,
        ends_at: None,
        is_recurring: false,
        search_text: card.search_text(),
        change_sequence: i64::from(u32::from_str_radix(&short_digest(&content)[..7], 16).unwrap_or(1)),
        content,
        deleted_at: None,
    }
}

fn fits(item: &CollectionItem, filters: &[TextFilter], needs_all: bool) -> bool {
    if filters.is_empty() {
        return true;
    }

    let Ok((_, component)) = Card::parse(&item.content) else {
        return false;
    };
    let is_met = |filter: &TextFilter| {
        let mut values = component.all(&filter.property).peekable();
        match &filter.text {
            _ if filter.is_missing => values.peek().is_none(),
            None => values.peek().is_some(),
            Some(text) => values.any(|line| line.value.to_lowercase().contains(text)),
        }
    };
    if needs_all { filters.iter().all(is_met) } else { filters.iter().any(is_met) }
}

fn bounds_of(range: TimeRange) -> (OffsetDateTime, OffsetDateTime) {
    let from = range.from.unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let to = range.to.unwrap_or_else(|| from.saturating_add(Duration::days(20 * 365)));
    (from, to)
}

fn since_token(token: &str, collection_id: Uuid) -> Option<i64> {
    let (id, sequence) = token.strip_prefix(SYNC_TOKEN_START)?.split_once(':')?;
    (Uuid::try_parse(id).ok()? == collection_id).then(|| sequence.parse().ok())?
}

fn refusal_answer(refusal: ItemRefusal, kind: CollectionKind) -> Response {
    let (namespace, invalid, conflict) = match kind {
        CollectionKind::Calendar => (CALDAV, "valid-calendar-data", "no-uid-conflict"),
        CollectionKind::Contacts => (CARDDAV, "valid-address-data", "no-uid-conflict"),
    };
    match refusal {
        ItemRefusal::Unreadable(_) => xml(StatusCode::FORBIDDEN, failed_condition(namespace, invalid)),
        ItemRefusal::UidTaken(_) => xml(StatusCode::FORBIDDEN, failed_condition(namespace, conflict)),
        ItemRefusal::TooLarge => xml(StatusCode::FORBIDDEN, failed_condition(namespace, "max-resource-size")),
        ItemRefusal::TooMany => status(StatusCode::INSUFFICIENT_STORAGE),
        ItemRefusal::Changed => status(StatusCode::PRECONDITION_FAILED),
        ItemRefusal::CollectionGone => status(StatusCode::NOT_FOUND),
    }
}

fn unsupported_report() -> Response {
    xml(StatusCode::FORBIDDEN, failed_condition(DAV, "supported-report"))
}

fn invalid_token() -> Response {
    xml(StatusCode::FORBIDDEN, failed_condition(DAV, "valid-sync-token"))
}

fn short_digest(text: &str) -> String {
    hex::encode(&digest(&SHA256, text.as_bytes()).as_ref()[..DIGEST_BYTES])
}

fn shortened(name: &str) -> String {
    name.chars().filter(|character| !character.is_control()).take(100).collect()
}

pub fn type_of(kind: CollectionKind) -> &'static str {
    match kind {
        CollectionKind::Calendar => CALENDAR_TYPE,
        CollectionKind::Contacts => CARD_TYPE,
    }
}

fn status(code: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    response
}

fn plain(code: StatusCode, text: &str) -> Response {
    file(code, "text/plain; charset=utf-8", None, Bytes::copy_from_slice(text.as_bytes()))
}

fn xml(code: StatusCode, document: String) -> Response {
    let mut response = Response::new(Body::from(document));
    *response.status_mut() = code;
    response.headers_mut().insert(header::CONTENT_TYPE, XML);
    response
}

fn multi_status(answer: &MultiStatus) -> Response {
    xml(StatusCode::MULTI_STATUS, answer.to_document())
}

fn file(code: StatusCode, content_type: &'static str, tag: Option<&str>, content: Bytes) -> Response {
    let mut response = Response::new(Body::from(content));
    *response.status_mut() = code;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-cache"));
    if let Some(tag) = tag {
        insert_tag(&mut response, tag);
    }

    response
}

fn insert_tag(response: &mut Response, tag: &str) {
    if let Ok(tag) = HeaderValue::try_from(tag) {
        response.headers_mut().insert(header::ETAG, tag);
    }
}
