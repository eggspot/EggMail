use std::sync::Arc;

use eggmail_calendar::{CalendarObject, Card};
use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_storage::Storage;
use eggmail_storage::records::{
    Collection, CollectionAccess, CollectionItem, CollectionKind, ItemCondition, ItemStoreResult, VisibleCollection,
};
use time::Duration;
use uuid::Uuid;

use crate::error::Result;

pub const LONGEST_ITEM: usize = 1024 * 1024;
pub const MOST_COLLECTIONS: usize = 50;
pub const COLORS: [&str; 9] = ["blue", "green", "orange", "purple", "red", "teal", "pink", "yellow", "gray"];
const MOST_ITEMS: i64 = 50_000;
const LONGEST_NAME: usize = 200;
const DAY: Duration = Duration::days(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemRefusal {
    Unreadable(String),
    TooLarge,
    TooMany,
    Changed,
    UidTaken(String),
    CollectionGone,
}

#[derive(Clone)]
pub struct PersonalCollections {
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
}

struct NewItem {
    uid: String,
    content: String,
    starts_at: Option<time::OffsetDateTime>,
    ends_at: Option<time::OffsetDateTime>,
    is_recurring: bool,
    search_text: String,
}

pub type Saved = std::result::Result<CollectionItem, ItemRefusal>;

impl PersonalCollections {
    pub fn new(storage: Arc<Storage>, clock: Arc<dyn Clock>) -> Self {
        Self { storage, clock }
    }

    pub async fn all(&self, user_id: Uuid, kind: CollectionKind) -> Result<Vec<Collection>> {
        let known = self.storage.config.collections(user_id, kind).await?;
        if known.is_empty() { Ok(vec![self.create(user_id, kind, default_name(kind), None).await?]) } else { Ok(known) }
    }

    pub async fn visible(&self, user_id: Uuid, kind: CollectionKind) -> Result<Vec<VisibleCollection>> {
        let own = self.all(user_id, kind).await?.into_iter();
        let to_visible = |collection| VisibleCollection { collection, access: CollectionAccess::Own };
        let mut visible: Vec<VisibleCollection> = own.map(to_visible).collect();
        visible.extend(self.storage.config.shared_collections(user_id, kind).await?);
        Ok(visible)
    }

    pub async fn default_of(&self, user_id: Uuid, kind: CollectionKind) -> Result<Collection> {
        let mut known = self.all(user_id, kind).await?;
        Ok(known.swap_remove(0))
    }

    pub async fn create(
        &self,
        user_id: Uuid,
        kind: CollectionKind,
        name: &str,
        color: Option<String>,
    ) -> Result<Collection> {
        let now = self.clock.now();
        let collection = Collection {
            id: ids::new_id_at(now),
            user_id,
            kind,
            name: name.to_owned(),
            color: color.or_else(|| (kind == CollectionKind::Calendar).then(|| COLORS[0].to_owned())),
            change_sequence: 0,
            created_at: now,
        };
        self.storage.config.set_collection(&collection).await?;
        Ok(collection)
    }

    pub async fn save_event(
        &self,
        collection_id: Uuid,
        name: Option<&str>,
        object: &CalendarObject,
        condition: ItemCondition,
    ) -> Result<Saved> {
        let uid = object.main().uid.clone();
        if object.events.iter().any(|event| event.uid != uid) {
            return Ok(Err(ItemRefusal::Unreadable("it holds events with different UIDs".to_owned())));
        }

        let (starts_at, ends_at) = object.span();
        let is_recurring = object.events.iter().any(|event| event.recurrence.is_some() || !event.additions.is_empty());
        let texts = object.events.iter().flat_map(|event| [&event.summary, &event.location]).flatten();
        let item = NewItem {
            uid,
            content: object.to_text(),
            starts_at: Some(starts_at.saturating_sub(DAY)),
            ends_at: ends_at.map(|ends_at| ends_at.saturating_add(DAY)),
            is_recurring,
            search_text: texts.cloned().collect::<Vec<_>>().join(" "),
        };
        self.save(collection_id, name, "ics", item, condition).await
    }

    pub async fn save_card(
        &self,
        collection_id: Uuid,
        name: Option<&str>,
        card: &Card,
        content: String,
        condition: ItemCondition,
    ) -> Result<Saved> {
        let item = NewItem {
            uid: card.uid.clone(),
            content,
            starts_at: None,
            ends_at: None,
            is_recurring: false,
            search_text: card.search_text(),
        };
        self.save(collection_id, name, "vcf", item, condition).await
    }

    pub async fn save_text(
        &self,
        collection: &Collection,
        name: &str,
        text: &str,
        condition: ItemCondition,
    ) -> Result<Saved> {
        let unreadable = |error: eggmail_calendar::CalendarError| Ok(Err(ItemRefusal::Unreadable(error.to_string())));
        match collection.kind {
            CollectionKind::Calendar => {
                let object = CalendarObject::parse(text);
                match object.and_then(|object| eggmail_calendar::invitation::without_method(&object)) {
                    Ok(object) => self.save_event(collection.id, Some(name), &object, condition).await,
                    Err(error) => unreadable(error),
                }
            }
            CollectionKind::Contacts => match Card::parse(text) {
                Ok((card, component)) => {
                    let card = if card.uid.is_empty() { Card { uid: name.to_owned(), ..card } } else { card };
                    self.save_card(collection.id, Some(name), &card, component.to_text(), condition).await
                }
                Err(error) => unreadable(error),
            },
        }
    }

    async fn save(
        &self,
        collection_id: Uuid,
        name: Option<&str>,
        extension: &str,
        item: NewItem,
        condition: ItemCondition,
    ) -> Result<Saved> {
        if item.content.len() > LONGEST_ITEM {
            return Ok(Err(ItemRefusal::TooLarge));
        }

        if item.uid.trim().is_empty() || item.uid.len() > LONGEST_ITEM / 1024 {
            return Ok(Err(ItemRefusal::Unreadable("the UID is missing or too long".to_owned())));
        }

        let config = &self.storage.config;
        let id = ids::new_id_at(self.clock.now());
        let name = name.map_or_else(|| format!("{}.{extension}", ids::compact(id)), str::to_owned);
        if !is_item_name(&name) {
            return Ok(Err(ItemRefusal::Unreadable("its address holds characters that are not allowed".to_owned())));
        }

        let is_new = config.collection_item(collection_id, &name).await?.is_none();
        if is_new && self.is_full(collection_id).await? {
            return Ok(Err(ItemRefusal::TooMany));
        }

        let stored = CollectionItem {
            collection_id,
            id,
            name,
            uid: item.uid,
            content: item.content,
            starts_at: item.starts_at,
            ends_at: item.ends_at,
            is_recurring: item.is_recurring,
            search_text: item.search_text,
            change_sequence: 0,
            deleted_at: None,
        };
        Ok(match config.put_item(&stored, condition).await? {
            ItemStoreResult::Stored(item) => Ok(item),
            ItemStoreResult::ConditionFailed => Err(ItemRefusal::Changed),
            ItemStoreResult::UidTaken(name) => Err(ItemRefusal::UidTaken(name)),
            ItemStoreResult::CollectionNotFound => Err(ItemRefusal::CollectionGone),
        })
    }

    async fn is_full(&self, collection_id: Uuid) -> Result<bool> {
        Ok(self.storage.config.count_items_beside(collection_id).await? >= MOST_ITEMS)
    }
}

pub fn is_hidden(item: &CollectionItem, access: CollectionAccess) -> bool {
    !access.is_own() && CalendarObject::parse(&item.content).is_ok_and(|object| is_private(&object))
}

pub fn is_private(object: &CalendarObject) -> bool {
    object.events.iter().any(|event| event.is_private)
}

pub fn is_item_name(name: &str) -> bool {
    (1..=LONGEST_NAME).contains(&name.len())
        && !matches!(name, "." | "..")
        && !name.chars().any(|character| character.is_control() || matches!(character, '/' | '\\' | '?' | '#'))
}

pub fn default_name(kind: CollectionKind) -> &'static str {
    match kind {
        CollectionKind::Calendar => "Calendar",
        CollectionKind::Contacts => "Contacts",
    }
}
