use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Session, SqlBuilder, values};
use crate::error::Result;
use crate::records::{
    Collection, CollectionAccess, CollectionChanges, CollectionItem, CollectionKind, CollectionShare, ItemCondition,
    ItemStoreResult, PushSubscription, UserPreference, VisibleCollection,
};
use crate::stores::stored::{self, Stored as _};
use crate::text;

const MAX_FOUND: usize = 1000;

impl ConfigStore {
    pub async fn user_preference(&self, user_id: Uuid) -> Result<Option<UserPreference>> {
        self.one("WHERE user_id = $1", values![user_id].into()).await
    }

    pub async fn set_user_preference(&self, preference: &UserPreference) -> Result<()> {
        self.upsert(preference.clone()).await
    }

    pub async fn push_subscriptions(&self, user_id: Uuid) -> Result<Vec<PushSubscription>> {
        self.all("WHERE user_id = $1 ORDER BY created_at, id", values![user_id].into()).await
    }

    pub async fn add_push_subscription(&self, subscription: &PushSubscription, most: usize) -> Result<()> {
        self.write((subscription.clone(), most), |session, (subscription, most)| {
            Box::pin(async move {
                let same = "DELETE FROM push_subscription WHERE endpoint = $1";
                session.execute(same, &values![&subscription.endpoint]).await?;
                stored::insert(session, subscription).await?;
                let oldest = "DELETE FROM push_subscription WHERE user_id = $1 AND id NOT IN \
                    (SELECT id FROM push_subscription WHERE user_id = $1 ORDER BY created_at DESC, id DESC LIMIT $2)";
                session.execute(oldest, &values![subscription.user_id, *most]).await.map(drop)
            })
        })
        .await
    }

    pub async fn delete_push_subscription(&self, id: Uuid) -> Result<bool> {
        Ok(self.change("DELETE FROM push_subscription WHERE id = $1", values![id].into()).await? > 0)
    }

    pub async fn delete_push_endpoint(&self, user_id: Uuid, endpoint: &str) -> Result<bool> {
        let sql = "DELETE FROM push_subscription WHERE user_id = $1 AND endpoint = $2";
        Ok(self.change(sql, values![user_id, endpoint.to_owned()].into()).await? > 0)
    }

    pub async fn collections(&self, user_id: Uuid, kind: CollectionKind) -> Result<Vec<Collection>> {
        self.all("WHERE user_id = $1 AND kind = $2 ORDER BY created_at, id", values![user_id, kind].into()).await
    }

    pub async fn collection(&self, user_id: Uuid, id: Uuid) -> Result<Option<Collection>> {
        self.one("WHERE id = $1 AND user_id = $2", values![id, user_id].into()).await
    }

    pub async fn shared_collections(&self, user_id: Uuid, kind: CollectionKind) -> Result<Vec<VisibleCollection>> {
        let shares: Vec<CollectionShare> = self.all("WHERE user_id = $1", values![user_id].into()).await?;
        if shares.is_empty() {
            return Ok(Vec::new());
        }

        let rest = "WHERE kind = $2 AND id IN (SELECT collection_id FROM collection_share WHERE user_id = $1) \
            ORDER BY created_at, id";
        let collections: Vec<Collection> = self.all(rest, values![user_id, kind].into()).await?;
        let to_visible = |collection: Collection| {
            let share = shares.iter().find(|share| share.collection_id == collection.id)?;
            Some(VisibleCollection { collection, access: share.access() })
        };
        Ok(collections.into_iter().filter_map(to_visible).collect())
    }

    pub async fn visible_collection(&self, user_id: Uuid, id: Uuid) -> Result<Option<VisibleCollection>> {
        let collection: Option<Collection> = self.one("WHERE id = $1", values![id].into()).await?;
        let Some(collection) = collection else {
            return Ok(None);
        };
        if collection.user_id == user_id {
            return Ok(Some(VisibleCollection { collection, access: CollectionAccess::Own }));
        }

        let rest = "WHERE collection_id = $1 AND user_id = $2";
        let share: Option<CollectionShare> = self.one(rest, values![id, user_id].into()).await?;
        Ok(share.map(|share| VisibleCollection { collection, access: share.access() }))
    }

    pub async fn collection_shares(&self, collection_id: Uuid) -> Result<Vec<CollectionShare>> {
        self.all("WHERE collection_id = $1 ORDER BY created_at, user_id", values![collection_id].into()).await
    }

    pub async fn set_collection_shares(&self, collection_id: Uuid, shares: &[CollectionShare]) -> Result<()> {
        self.write((collection_id, shares.to_vec()), |session, (collection_id, shares)| {
            Box::pin(async move {
                session
                    .execute("DELETE FROM collection_share WHERE collection_id = $1", &values![*collection_id])
                    .await?;
                stored::insert_all(session, shares).await
            })
        })
        .await
    }

    pub async fn leave_collection(&self, collection_id: Uuid, user_id: Uuid) -> Result<bool> {
        let sql = "DELETE FROM collection_share WHERE collection_id = $1 AND user_id = $2";
        Ok(self.change(sql, values![collection_id, user_id].into()).await? > 0)
    }

    pub async fn set_collection(&self, collection: &Collection) -> Result<()> {
        self.write(collection.clone(), |session, collection| {
            Box::pin(async move {
                let changed = "UPDATE collection SET name = $2, color = $3 WHERE id = $1 AND user_id = $4";
                let parameters = values![collection.id, &collection.name, &collection.color, collection.user_id];
                if session.execute(changed, &parameters).await? == 0 {
                    stored::insert(session, collection).await?;
                }

                Ok(())
            })
        })
        .await
    }

    pub async fn delete_collection(&self, user_id: Uuid, id: Uuid) -> Result<bool> {
        self.write((user_id, id), |session, (user_id, id)| {
            Box::pin(async move {
                let sql = "DELETE FROM collection WHERE id = $1 AND user_id = $2";
                let is_deleted = session.execute(sql, &values![*id, *user_id]).await? > 0;
                if is_deleted {
                    session.execute("DELETE FROM collection_item WHERE collection_id = $1", &values![*id]).await?;
                    session.execute("DELETE FROM collection_share WHERE collection_id = $1", &values![*id]).await?;
                }

                Ok(is_deleted)
            })
        })
        .await
    }

    pub async fn collection_items(&self, collection_id: Uuid) -> Result<Vec<CollectionItem>> {
        let rest = "WHERE collection_id = $1 AND deleted_at IS NULL ORDER BY id";
        self.all(rest, values![collection_id].into()).await
    }

    pub async fn collection_item(&self, collection_id: Uuid, name: &str) -> Result<Option<CollectionItem>> {
        if !text::is_storable(name) {
            return Ok(None);
        }

        let rest = "WHERE collection_id = $1 AND name = $2 AND deleted_at IS NULL";
        self.one(rest, values![collection_id, name.to_owned()].into()).await
    }

    pub async fn collection_item_by_uid(&self, collection_id: Uuid, uid: &str) -> Result<Option<CollectionItem>> {
        if !text::is_storable(uid) {
            return Ok(None);
        }

        let rest = "WHERE collection_id = $1 AND uid = $2 AND deleted_at IS NULL ORDER BY id LIMIT 1";
        self.one(rest, values![collection_id, uid.to_owned()].into()).await
    }

    pub async fn collection_item_by_id(&self, user_id: Uuid, id: Uuid) -> Result<Option<CollectionItem>> {
        let rest = "WHERE id = $1 AND deleted_at IS NULL AND (collection_id IN \
            (SELECT id FROM collection WHERE user_id = $2) OR collection_id IN \
            (SELECT collection_id FROM collection_share WHERE user_id = $2))";
        self.one(rest, values![id, user_id].into()).await
    }

    pub async fn items_with_uid(&self, user_id: Uuid, uid: &str) -> Result<Vec<CollectionItem>> {
        if !text::is_storable(uid) {
            return Ok(Vec::new());
        }

        let rest = "WHERE uid = $1 AND deleted_at IS NULL AND collection_id IN \
            (SELECT id FROM collection WHERE user_id = $2) ORDER BY id";
        self.all(rest, values![uid.to_owned(), user_id].into()).await
    }

    pub async fn items_between(
        &self,
        collection_ids: &[Uuid],
        from: OffsetDateTime,
        to: OffsetDateTime,
    ) -> Result<Vec<CollectionItem>> {
        if collection_ids.is_empty() {
            return Ok(Vec::new());
        }

        self.read((collection_ids.to_vec(), from, to), |session, (ids, from, to)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(stored::select_sql::<CollectionItem>("WHERE collection_id IN "));
                sql.in_list(ids).push(" AND deleted_at IS NULL AND starts_at < ").bind(*to);
                sql.push(" AND (is_recurring = ").bind(true).push(" OR ends_at IS NULL OR ends_at > ").bind(*from);
                sql.push(") ORDER BY starts_at, id");
                session.records(sql.sql(), sql.parameters(), CollectionItem::read).await
            })
        })
        .await
    }

    pub async fn search_items(&self, collection_ids: &[Uuid], part: &str, limit: usize) -> Result<Vec<CollectionItem>> {
        if collection_ids.is_empty() || !text::is_storable(part) {
            return Ok(Vec::new());
        }

        let input = (collection_ids.to_vec(), part.to_lowercase(), limit.clamp(1, MAX_FOUND));
        self.read(input, |session, (ids, part, limit)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(stored::select_sql::<CollectionItem>("WHERE collection_id IN "));
                sql.in_list(ids).push(" AND deleted_at IS NULL");
                if !part.is_empty() {
                    let pattern = format!("%{}%", text::escape_like(part));
                    sql.push(" AND search_text LIKE ").bind(pattern).push(" ESCAPE '\\'");
                }

                sql.push(" ORDER BY search_text, id LIMIT ").bind(*limit);
                session.records(sql.sql(), sql.parameters(), CollectionItem::read).await
            })
        })
        .await
    }

    pub async fn put_item(&self, item: &CollectionItem, condition: ItemCondition) -> Result<ItemStoreResult> {
        let item = CollectionItem { search_text: item.search_text.to_lowercase(), ..item.clone() };
        self.write((item, condition), |session, (item, condition)| Box::pin(put_item(session, item, *condition))).await
    }

    pub async fn delete_item(
        &self,
        collection_id: Uuid,
        name: &str,
        condition: ItemCondition,
        now: OffsetDateTime,
    ) -> Result<Option<bool>> {
        self.write(
            (collection_id, name.to_owned(), condition, now),
            |session, (collection_id, name, condition, now)| {
                Box::pin(async move {
                    let Some(current) = item_named(session, *collection_id, name).await? else {
                        return Ok(None);
                    };
                    if current.deleted_at.is_some() {
                        return Ok(None);
                    }

                    if matches!(condition, ItemCondition::IfUnchanged(sequence) if *sequence != current.change_sequence)
                    {
                        return Ok(Some(false));
                    }

                    let Some(change_sequence) = next_change(session, *collection_id).await? else {
                        return Ok(None);
                    };
                    let sql = "UPDATE collection_item SET content = '', search_text = '', deleted_at = $3, \
                    change_sequence = $4 WHERE collection_id = $1 AND id = $2";
                    session.execute(sql, &values![*collection_id, current.id, *now, change_sequence]).await?;
                    Ok(Some(true))
                })
            },
        )
        .await
    }

    pub async fn collection_changes(&self, collection_id: Uuid, since: i64) -> Result<Option<CollectionChanges>> {
        self.read((collection_id, since), |session, (collection_id, since)| {
            Box::pin(async move {
                let latest = "SELECT change_sequence FROM collection WHERE id = $1";
                let latest = session.record(latest, &values![*collection_id], crate::engine::Row::int).await?;
                let Some(latest) = latest.filter(|latest| since <= latest) else {
                    return Ok(None);
                };
                let rest = "WHERE collection_id = $1 AND change_sequence > $2 ORDER BY change_sequence";
                let items: Vec<CollectionItem> =
                    stored::select(session, rest, &values![*collection_id, *since]).await?;
                let (removed, changed): (Vec<_>, Vec<_>) =
                    items.into_iter().partition(|item| item.deleted_at.is_some());
                let removed = removed.into_iter().filter(|_| *since > 0).map(|item| item.name).collect();
                Ok(Some(CollectionChanges { latest, changed, removed }))
            })
        })
        .await
    }

    pub async fn count_items_beside(&self, collection_id: Uuid) -> Result<i64> {
        let count = self
            .read(collection_id, |session, collection_id| {
                Box::pin(async move {
                    let sql = "SELECT COUNT(*) FROM collection_item WHERE deleted_at IS NULL AND collection_id IN \
                        (SELECT id FROM collection WHERE user_id = \
                        (SELECT user_id FROM collection WHERE id = $1))";
                    session.record(sql, &values![*collection_id], crate::engine::Row::int).await
                })
            })
            .await?;
        Ok(count.unwrap_or_default())
    }
}

async fn item_named(session: &mut Session, collection_id: Uuid, name: &str) -> Result<Option<CollectionItem>> {
    let rest = "WHERE collection_id = $1 AND name = $2";
    stored::select_one(session, rest, &values![collection_id, name.to_owned()]).await
}

async fn next_change(session: &mut Session, collection_id: Uuid) -> Result<Option<i64>> {
    let sql = "UPDATE collection SET change_sequence = change_sequence + 1 WHERE id = $1 RETURNING change_sequence";
    session.record(sql, &values![collection_id], crate::engine::Row::int).await
}

async fn put_item(session: &mut Session, item: &CollectionItem, condition: ItemCondition) -> Result<ItemStoreResult> {
    let Some(change_sequence) = next_change(session, item.collection_id).await? else {
        return Ok(ItemStoreResult::CollectionNotFound);
    };
    let current = item_named(session, item.collection_id, &item.name).await?;
    let existing = current.as_ref().filter(|current| current.deleted_at.is_none());
    let is_refused = match condition {
        ItemCondition::Always => false,
        ItemCondition::IfNew => existing.is_some(),
        ItemCondition::IfUnchanged(sequence) => existing.is_none_or(|current| current.change_sequence != sequence),
    };
    if is_refused {
        return Ok(ItemStoreResult::ConditionFailed);
    }

    let same_uid = "WHERE collection_id = $1 AND uid = $2 AND name <> $3 AND deleted_at IS NULL LIMIT 1";
    let parameters = values![item.collection_id, &item.uid, &item.name];
    if let Some(other) = stored::select_one::<CollectionItem>(session, same_uid, &parameters).await? {
        return Ok(ItemStoreResult::UidTaken(other.name));
    }

    let id = current.map_or(item.id, |current| current.id);
    let stored_item = CollectionItem { id, change_sequence, deleted_at: None, ..item.clone() };
    stored::upsert(session, &stored_item).await?;
    Ok(ItemStoreResult::Stored(stored_item))
}
