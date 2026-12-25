use std::collections::HashMap;

use bytes::Bytes;
use eggmail_calendar::{Card, CardEntry, Component};
use eggmail_core::{EmailAddress, ids};
use eggmail_mime::AddressEntry;
use eggmail_storage::records::{
    CollectionAccess, CollectionItem, CollectionKind, ItemCondition, MailboxPermission, VisibleCollection,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::calendars::{names_of_owners, read_only};
use crate::api::BASE_PATH;
use crate::api::answers::{self, Answer, Listing};
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::downloads::Download;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::text::{is_longer_than, is_name};
use crate::personal_collections::{ItemRefusal, Saved};

const LONGEST_NAME: usize = 200;
const LONGEST_LINE: usize = 500;
const LONGEST_NOTE: usize = 10_000;
const MOST_ENTRIES: usize = 50;
const LARGEST_IMPORT: usize = 20 * 1024 * 1024;
const MOST_LISTED: usize = 1000;
const DEFAULT_LISTED: usize = 500;
const DEFAULT_SUGGESTIONS: usize = 10;
const MOST_SUGGESTIONS: usize = 50;
const LONGEST_PART: usize = 200;
const KINDS: [&str; 6] = ["home", "work", "cell", "fax", "main", "other"];

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct ContactRequest {
    name: String,
    given_name: Option<String>,
    family_name: Option<String>,
    nickname: Option<String>,
    organization: Option<String>,
    title: Option<String>,
    emails: Vec<EntryBody>,
    phones: Vec<EntryBody>,
    addresses: Vec<EntryBody>,
    birthday: Option<String>,
    url: Option<String>,
    note: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryBody {
    value: String,
    kind: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContactAnswer {
    id: String,
    name: String,
    given_name: Option<String>,
    family_name: Option<String>,
    nickname: Option<String>,
    organization: Option<String>,
    title: Option<String>,
    emails: Vec<EntryBody>,
    phones: Vec<EntryBody>,
    addresses: Vec<EntryBody>,
    birthday: Option<String>,
    url: Option<String>,
    note: Option<String>,
    owner: Option<String>,
    may_change: bool,
}

struct Books {
    books: Vec<VisibleCollection>,
    names: HashMap<Uuid, String>,
}

impl Books {
    async fn of(call: &Call, person: &Person) -> Result<Self, ApiError> {
        let books = call.api.collections.visible(person.user_id, CollectionKind::Contacts).await?;
        let names = names_of_owners(call, person, &books).await?;
        Ok(Self { books, names })
    }

    fn ids(&self) -> Vec<Uuid> {
        self.books.iter().map(|book| book.collection.id).collect()
    }

    fn answer(&self, item: &CollectionItem) -> Option<ContactAnswer> {
        let book = self.books.iter().find(|book| book.collection.id == item.collection_id)?;
        let owner = self.names.get(&book.collection.user_id).filter(|_| !book.access.is_own()).cloned();
        Some(ContactAnswer { owner, may_change: book.access.may_write(), ..contact_answer(item)? })
    }
}

#[derive(Serialize)]
struct ImportAnswer {
    imported: usize,
    skipped: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DirectoryAnswer {
    name: String,
    address: String,
    is_group: bool,
}

pub async fn list(call: Call) -> Answer {
    let person = call.person().await?;
    let mut query = call.query();
    let part = query.text("q", LONGEST_PART).unwrap_or_default();
    let limit = query.number("limit", DEFAULT_LISTED, 1, MOST_LISTED);
    query.check()?;
    let books = Books::of(&call, &person).await?;
    let items = call.api.storage.config.search_items(&books.ids(), part.trim(), limit).await?;
    let mut contacts: Vec<ContactAnswer> = items.iter().filter_map(|item| books.answer(item)).collect();
    contacts.sort_by_cached_key(|contact| contact.name.to_lowercase());
    answers::ok(&Listing { items: contacts, next_cursor: None })
}

pub async fn show(call: Call) -> Answer {
    let person = call.person().await?;
    let found = find(&call, &person).await?;
    answers::ok(&Books::of(&call, &person).await?.answer(&found.item).ok_or_else(unknown_contact)?)
}

pub async fn create(call: Call) -> Answer {
    let person = call.person().await?;
    let request: ContactRequest = call.read().await?;
    let uid = Uuid::new_v4().to_string();
    let card = checked(request, &uid)?;
    let book = call.api.collections.default_of(person.user_id, CollectionKind::Contacts).await?;
    let content = card.to_component().to_text();
    let saved = call.api.collections.save_card(book.id, None, &card, content, ItemCondition::IfNew).await?;
    let contact = contact_answer(&done(saved)?).ok_or_else(unknown_contact)?;
    answers::created(&format!("{BASE_PATH}/mail/contacts/{}", contact.id), &contact)
}

pub async fn replace(call: Call) -> Answer {
    let person = call.person().await?;
    let Found { item, mut component } = find_to_change(&call, &person).await?;
    let request: ContactRequest = call.read().await?;
    let card = checked(request, &item.uid)?;
    card.write_to(&mut component);
    let condition = ItemCondition::IfUnchanged(item.change_sequence);
    let content = component.to_text();
    let saved = call.api.collections.save_card(item.collection_id, Some(&item.name), &card, content, condition).await?;
    answers::ok(&Books::of(&call, &person).await?.answer(&done(saved)?).ok_or_else(unknown_contact)?)
}

pub async fn remove(call: Call) -> Answer {
    let person = call.person().await?;
    let Found { item, .. } = find_to_change(&call, &person).await?;
    let config = &call.api.storage.config;
    config.delete_item(item.collection_id, &item.name, ItemCondition::Always, call.api.clock.now()).await?;
    answers::no_content()
}

pub async fn import(call: Call) -> Answer {
    let person = call.person().await?;
    let content = call.read_bytes(LARGEST_IMPORT).await?;
    let text = String::from_utf8_lossy(&content);
    let cards = cards_in(&text)?;
    let book = call.api.collections.default_of(person.user_id, CollectionKind::Contacts).await?;
    let (mut imported, mut skipped) = (0, 0);
    for component in cards {
        let Ok(card) = Card::of_component(&component) else {
            skipped += 1;
            continue;
        };
        let uid = if card.uid.is_empty() { Uuid::new_v4().to_string() } else { card.uid.clone() };
        let card = Card { uid, ..card };
        let mut component = component;
        component.set_text("UID", Some(&card.uid));
        let content = component.to_text();
        match call.api.collections.save_card(book.id, None, &card, content, ItemCondition::IfNew).await? {
            Ok(_) => imported += 1,
            Err(ItemRefusal::TooMany) => return Err(refused(ItemRefusal::TooMany)),
            Err(_) => skipped += 1,
        }
    }

    answers::ok(&ImportAnswer { imported, skipped })
}

pub async fn export(call: Call) -> Answer {
    let person = call.person().await?;
    let mut content = String::new();
    for book in call.api.collections.all(person.user_id, CollectionKind::Contacts).await? {
        for item in call.api.storage.config.collection_items(book.id).await? {
            content.push_str(&item.content);
        }
    }

    let download = Download {
        content: Bytes::from(content),
        content_type: "text/vcard; charset=utf-8",
        file_name: "contacts.vcf".to_owned(),
        original_content_type: None,
    };
    download.into_answer()
}

pub async fn directory(call: Call) -> Answer {
    let person = call.person().await?;
    let mut query = call.query();
    let part = query.text("q", LONGEST_PART).unwrap_or_default();
    let limit = query.number("limit", DEFAULT_LISTED, 1, MOST_LISTED);
    query.check()?;
    let entries = call.api.storage.config.directory(person.tenant.id, part.trim(), limit).await?;
    let to_answer = |entry: eggmail_storage::records::DirectoryEntry| DirectoryAnswer {
        name: entry.name,
        address: entry.address,
        is_group: entry.is_group,
    };
    answers::ok(&Listing { items: entries.into_iter().map(to_answer).collect(), next_cursor: None })
}

pub async fn suggestions(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let mut query = call.query();
    let part = query.text("q", LONGEST_PART).unwrap_or_default();
    let limit = query.number("limit", DEFAULT_SUGGESTIONS, 1, MOST_SUGGESTIONS);
    query.check()?;
    let part = part.trim();
    let written = call.api.storage.mail.find_contacts(open.mailbox.id, part, limit).await?;
    let mut found: Vec<AddressEntry> =
        written.into_iter().map(|contact| AddressEntry { name: contact.name, address: contact.address }).collect();
    if found.len() < limit && !part.is_empty() {
        let books = call.api.collections.visible(open.person.user_id, CollectionKind::Contacts).await?;
        let ids: Vec<Uuid> = books.iter().map(|book| book.collection.id).collect();
        for item in call.api.storage.config.search_items(&ids, part, limit).await? {
            let card = Card::parse(&item.content).map(|(card, _)| card).unwrap_or_default();
            for email in card.emails {
                add(&mut found, AddressEntry { name: Some(card.full_name.clone()), address: email.value });
            }
        }

        for entry in call.api.storage.config.directory(open.person.tenant.id, part, limit).await? {
            add(&mut found, AddressEntry { name: Some(entry.name), address: entry.address });
        }
    }

    found.truncate(limit);
    answers::ok(&Listing { items: found, next_cursor: None })
}

fn add(found: &mut Vec<AddressEntry>, entry: AddressEntry) {
    match found.iter_mut().find(|known| known.address.eq_ignore_ascii_case(&entry.address)) {
        Some(known) => known.name = known.name.take().or(entry.name),
        None => found.push(entry),
    }
}

struct Found {
    item: CollectionItem,
    component: Component,
}

async fn find(call: &Call, person: &Person) -> Result<Found, ApiError> {
    let id = call.path_id("contactId").ok_or_else(unknown_contact)?;
    let item = call.api.storage.config.collection_item_by_id(person.user_id, id).await?.ok_or_else(unknown_contact)?;
    let (_, component) = Card::parse(&item.content).map_err(|_| unknown_contact())?;
    Ok(Found { item, component })
}

async fn find_to_change(call: &Call, person: &Person) -> Result<Found, ApiError> {
    let found = find(call, person).await?;
    let book = call.api.storage.config.visible_collection(person.user_id, found.item.collection_id).await?;
    let access = book.map_or(CollectionAccess::Read, |book| book.access);
    if access.may_write() { Ok(found) } else { Err(read_only()) }
}

fn cards_in(text: &str) -> Result<Vec<Component>, ApiError> {
    let mut cards = Vec::new();
    for part in text.split_inclusive("END:VCARD") {
        if part.trim().is_empty() {
            continue;
        }

        let components = Component::parse_all(part.trim_start())
            .map_err(|error| ApiError::invalid("$", format!("This is no file with contact cards (.vcf): {error}.")))?;
        cards.extend(components.into_iter().filter(|component| component.name == "VCARD"));
    }

    if cards.is_empty() { Err(ApiError::invalid("$", "The file holds no contact cards.")) } else { Ok(cards) }
}

fn checked(request: ContactRequest, uid: &str) -> Result<Card, ApiError> {
    let mut errors = FieldErrors::default();
    let mut line = |value: Option<String>, field: &'static str| {
        let value = value.map(|value| value.trim().to_owned()).filter(|value| !value.is_empty())?;
        if !is_name(&value, LONGEST_LINE) {
            errors.add(field, format!("At most {LONGEST_LINE} characters on one line."));
        }

        Some(value)
    };
    let given_name = line(request.given_name, "givenName");
    let family_name = line(request.family_name, "familyName");
    let nickname = line(request.nickname, "nickname");
    let organization = line(request.organization, "organization");
    let title = line(request.title, "title");
    let url = line(request.url, "url");
    let birthday = line(request.birthday, "birthday");
    if birthday.as_deref().is_some_and(|birthday| !is_birthday(birthday)) {
        errors.add("birthday", "Write a day like 1990-04-05, or --04-05 without the year.");
    }

    let note = request.note.filter(|note| !note.trim().is_empty());
    if note.as_deref().is_some_and(|note| is_longer_than(note, LONGEST_NOTE)) {
        errors.add("note", format!("At most {LONGEST_NOTE} characters."));
    }

    let emails = entries(request.emails, "emails", &mut errors);
    for (index, email) in emails.iter().enumerate() {
        if EmailAddress::parse(&email.value, true).is_ok_and(|address| !address.is_null()) {
            continue;
        }

        errors.add(format!("emails[{index}].value"), "Not a valid email address.");
    }

    let phones = entries(request.phones, "phones", &mut errors);
    let addresses = entries(request.addresses, "addresses", &mut errors);
    let written = [given_name.as_deref(), family_name.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let name = [request.name.trim(), written.as_str(), organization.as_deref().unwrap_or_default()]
        .into_iter()
        .chain(emails.iter().map(|email| email.value.as_str()))
        .find(|name| !name.is_empty())
        .unwrap_or_default()
        .to_owned();
    if !is_name(&name, LONGEST_NAME) {
        errors.add("name", format!("Write a name of 1 to {LONGEST_NAME} characters, or an email address."));
    }

    errors.check()?;
    Ok(Card {
        uid: uid.to_owned(),
        full_name: name,
        given_name,
        family_name,
        nickname,
        organization,
        title,
        emails,
        phones,
        addresses,
        birthday,
        url,
        note,
    })
}

fn entries(written: Vec<EntryBody>, field: &'static str, errors: &mut FieldErrors) -> Vec<CardEntry> {
    if written.len() > MOST_ENTRIES {
        errors.add(field, format!("At most {MOST_ENTRIES}."));
    }

    let mut entries = Vec::with_capacity(written.len().min(MOST_ENTRIES));
    for (index, entry) in written.into_iter().take(MOST_ENTRIES).enumerate() {
        let value = entry.value.trim().to_owned();
        if value.is_empty() || is_longer_than(&value, LONGEST_LINE) {
            errors.add(format!("{field}[{index}].value"), format!("Write 1 to {LONGEST_LINE} characters."));
        }

        if entry.kind.as_deref().is_some_and(|kind| !KINDS.contains(&kind)) {
            errors.add(format!("{field}[{index}].kind"), format!("Must be one of: {}.", KINDS.join(", ")));
        }

        entries.push(CardEntry { value, kind: entry.kind });
    }

    entries
}

fn is_birthday(text: &str) -> bool {
    let has_form = |form: &str| {
        text.len() == form.len()
            && text.bytes().zip(form.bytes()).all(|(byte, wanted)| match wanted {
                b'0' => byte.is_ascii_digit(),
                wanted => byte == wanted,
            })
    };
    has_form("0000-00-00") || has_form("--00-00")
}

fn contact_answer(item: &CollectionItem) -> Option<ContactAnswer> {
    let (card, _) = Card::parse(&item.content).ok()?;
    let entries = |entries: Vec<CardEntry>| {
        entries.into_iter().map(|entry| EntryBody { value: entry.value, kind: entry.kind }).collect()
    };
    Some(ContactAnswer {
        id: ids::compact(item.id),
        name: card.full_name,
        given_name: card.given_name,
        family_name: card.family_name,
        nickname: card.nickname,
        organization: card.organization,
        title: card.title,
        emails: entries(card.emails),
        phones: entries(card.phones),
        addresses: entries(card.addresses),
        birthday: card.birthday,
        url: card.url,
        note: card.note,
        owner: None,
        may_change: true,
    })
}

pub fn done(saved: Saved) -> Result<CollectionItem, ApiError> {
    saved.map_err(refused)
}

pub fn refused(refusal: ItemRefusal) -> ApiError {
    match refusal {
        ItemRefusal::Unreadable(problem) => ApiError::invalid("$", format!("It cannot be read: {problem}.")),
        ItemRefusal::TooLarge => ApiError::too_large("The entry is larger than 1 MiB."),
        ItemRefusal::TooMany => {
            ApiError::conflict("There are as many entries as one person can have.").reason("too_many_entries")
        }
        ItemRefusal::Changed => {
            ApiError::conflict("The entry was changed or deleted meanwhile. Load it again.").reason("changed_meanwhile")
        }
        ItemRefusal::UidTaken(_) => ApiError::conflict("The same entry is there already.").reason("already_there"),
        ItemRefusal::CollectionGone => ApiError::not_found("The calendar or address book is gone."),
    }
}

fn unknown_contact() -> ApiError {
    ApiError::not_found("Contact not found.")
}
