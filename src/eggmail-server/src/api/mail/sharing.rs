use eggmail_core::ids;
use eggmail_storage::records::{CollectionKind, CollectionShare, MailboxStatus, VisibleCollection};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::calendars::{count_shares, names_of_owners};
use crate::api::answers::{self, Answer, Listing};
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::people::names_of;
use crate::mailboxes::invitations::owners_of;

const MOST_PEOPLE: usize = 200;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SharingRequest {
    people: Vec<PersonRequest>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PersonRequest {
    user_id: Option<String>,
    address: Option<String>,
    #[serde(default)]
    can_write: bool,
}

#[derive(Serialize)]
struct SharingAnswer {
    people: Vec<PersonAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PersonAnswer {
    user_id: String,
    name: String,
    can_write: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AddressBookAnswer {
    id: String,
    name: String,
    access: &'static str,
    owner: Option<String>,
    shared_with: usize,
}

pub async fn address_books(call: Call) -> Answer {
    let person = call.person().await?;
    let books = call.api.collections.visible(person.user_id, CollectionKind::Contacts).await?;
    let names = names_of_owners(&call, &person, &books).await?;
    let mut items = Vec::with_capacity(books.len());
    for book in books {
        let shared_with = count_shares(&call, &book).await?;
        items.push(AddressBookAnswer {
            id: ids::compact(book.collection.id),
            owner: names.get(&book.collection.user_id).filter(|_| !book.access.is_own()).cloned(),
            name: book.collection.name,
            access: book.access.name(),
            shared_with,
        });
    }

    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn show(call: Call) -> Answer {
    let person = call.person().await?;
    let collection = own_collection(&call, &person).await?;
    let shares = call.api.storage.config.collection_shares(collection.collection.id).await?;
    answers::ok(&answer_of(&call, &person, shares).await?)
}

pub async fn set(call: Call) -> Answer {
    let person = call.person().await?;
    let collection = own_collection(&call, &person).await?;
    let request: SharingRequest = call.read().await?;
    if request.people.len() > MOST_PEOPLE {
        return Err(ApiError::invalid("people", format!("At most {MOST_PEOPLE} people.")));
    }

    let config = &call.api.storage.config;
    let id = collection.collection.id;
    let known = config.collection_shares(id).await?;
    let now = call.api.clock.now();
    let mut errors = FieldErrors::default();
    let mut shares: Vec<CollectionShare> = Vec::new();
    for (index, wanted) in request.people.iter().enumerate() {
        let found = people_named(&call, &person, wanted, &known).await?;
        if found.is_empty() {
            errors.add(format!("people[{index}]"), "Name somebody of the company by the address of their mailbox.");
        }

        for user_id in found {
            let created_at = known.iter().find(|share| share.user_id == user_id).map_or(now, |share| share.created_at);
            let share = CollectionShare { collection_id: id, user_id, can_write: wanted.can_write, created_at };
            match shares.iter_mut().find(|share| share.user_id == user_id) {
                Some(twice) => twice.can_write |= wanted.can_write,
                None => shares.push(share),
            }
        }
    }

    errors.check()?;
    config.set_collection_shares(id, &shares).await?;
    let answer = answer_of(&call, &person, shares).await?;
    call.note_object(&collection.collection.name);
    call.note_detail("people", answer.people.iter().map(|person| person.name.clone()).collect::<Vec<_>>());
    answers::ok(&answer)
}

pub async fn leave(call: Call) -> Answer {
    let person = call.person().await?;
    let collection = visible_collection(&call, &person).await?;
    if collection.access.is_own() {
        let detail = "It is your own. Stop sharing it, or delete it.";
        return Err(ApiError::conflict(detail).reason("own_collection"));
    }

    call.api.storage.config.leave_collection(collection.collection.id, person.user_id).await?;
    call.note_object(&collection.collection.name);
    answers::no_content()
}

async fn people_named(
    call: &Call,
    person: &Person,
    wanted: &PersonRequest,
    known: &[CollectionShare],
) -> Result<Vec<Uuid>, ApiError> {
    if let Some(user_id) = &wanted.user_id {
        let id = Uuid::try_parse(user_id).ok();
        return Ok(known.iter().filter(|share| Some(share.user_id) == id).map(|share| share.user_id).collect());
    }

    let address = wanted.address.as_deref().unwrap_or_default().trim().to_lowercase();
    let mailbox = call.api.storage.config.mailbox_by_address(&address).await?;
    let mailbox =
        mailbox.filter(|mailbox| mailbox.tenant_id == person.tenant.id && mailbox.status == MailboxStatus::Active);
    let Some(mailbox) = mailbox else {
        return Ok(Vec::new());
    };
    let owners = owners_of(&call.api.storage, mailbox.id).await?;
    Ok(owners.into_iter().filter(|owner| *owner != person.user_id).collect())
}

async fn answer_of(call: &Call, person: &Person, shares: Vec<CollectionShare>) -> Result<SharingAnswer, ApiError> {
    let names = names_of(&call.api, &person.tenant).await?;
    let to_person = |share: CollectionShare| {
        let name = names.get(&share.user_id)?.clone();
        Some(PersonAnswer { user_id: ids::compact(share.user_id), name, can_write: share.can_write })
    };
    Ok(SharingAnswer { people: shares.into_iter().filter_map(to_person).collect() })
}

async fn visible_collection(call: &Call, person: &Person) -> Result<VisibleCollection, ApiError> {
    let unknown = || ApiError::not_found("Calendar or address book not found.");
    let id = call.path_id("collectionId").ok_or_else(unknown)?;
    call.api.storage.config.visible_collection(person.user_id, id).await?.ok_or_else(unknown)
}

async fn own_collection(call: &Call, person: &Person) -> Result<VisibleCollection, ApiError> {
    let collection = visible_collection(call, person).await?;
    if collection.access.is_own() {
        return Ok(collection);
    }

    Err(ApiError::forbidden("Only the owner decides who sees it.").reason("not_the_owner"))
}
