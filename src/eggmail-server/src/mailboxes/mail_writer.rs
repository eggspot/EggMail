use std::sync::Arc;

use eggmail_core::BoxFuture;
use eggmail_core::futures::join_all;
use eggmail_storage::records::{BodyKind, MailStoreResult, NewMailMessage};
use eggmail_storage::stores::mail::MailStore;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::Result;
use crate::object_storage::ObjectStorage;

#[derive(Clone)]
pub struct MailWriter {
    store: MailStore,
    objects: Option<Arc<ObjectStorage>>,
}

impl MailWriter {
    pub fn new(store: MailStore, objects: Option<Arc<ObjectStorage>>) -> Self {
        Self { store, objects }
    }

    pub async fn add(&self, messages: Vec<NewMailMessage>) -> Result<Vec<MailStoreResult>> {
        let moved = messages.into_iter().map(|message| Box::pin(self.with_stored_body(message)) as BoxFuture<'_, _>);
        Ok(self.store.add(join_all(moved).await).await?)
    }

    pub async fn replace_draft(
        &self,
        previous_id: Option<Uuid>,
        draft: NewMailMessage,
        now: OffsetDateTime,
    ) -> Result<MailStoreResult> {
        let draft = self.with_stored_body(draft).await;
        Ok(self.store.replace_draft(previous_id, draft, now).await?)
    }

    async fn with_stored_body(&self, message: NewMailMessage) -> NewMailMessage {
        let object_key = match &self.objects {
            Some(objects) => objects.store_in_time(BodyKind::Mail, message.tenant_id, &message.raw).await,
            None => None,
        };
        NewMailMessage { object_key, ..message }
    }
}
