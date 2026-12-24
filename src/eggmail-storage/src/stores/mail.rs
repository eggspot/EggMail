mod agents;
mod folders;
mod holds;
mod lookups;
mod message_rows;
mod messages;
mod open_mailbox;
mod organizing;
mod queries;
mod upkeep;

use std::sync::Arc;

use time::OffsetDateTime;
use uuid::Uuid;

pub use self::folders::normalize_folder_name;
use self::open_mailbox::OpenMailbox;
use super::shared::Shared;
use super::stored;
use crate::engine::{Part, Session, Work, values};
use crate::error::{Result, StorageError};

pub const MAX_PAGE_SIZE: usize = 200;
pub const MAX_FOLDERS: usize = 500;
pub const MAX_FOLDER_NAME_LENGTH: usize = 255;
pub const MAX_BATCH: usize = 1000;

#[derive(Clone)]
pub struct MailStore {
    shared: Arc<Shared>,
}

impl MailStore {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    pub async fn ensure_mailbox(&self, tenant_id: Uuid, mailbox_id: Uuid, now: OffsetDateTime) -> Result<()> {
        let exists = self
            .read(mailbox_id, |session, mailbox_id| {
                Box::pin(async move {
                    stored::exists(session, "mail_state WHERE mailbox_id = $1", &values![*mailbox_id]).await
                })
            })
            .await?;
        if exists {
            return Ok(());
        }

        self.write((tenant_id, mailbox_id, now), |session, (tenant_id, mailbox_id, now)| {
            Box::pin(async move {
                OpenMailbox::open_or_create(session, *tenant_id, *mailbox_id, *now).await?.save(true).await
            })
        })
        .await
    }

    async fn read<I, T, F>(&self, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        self.shared.database.read(Part::Mail, input, work).await
    }

    async fn write<I, T, F>(&self, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        self.shared.gate.require_open()?;
        self.shared.database.write(Part::Mail, input, work).await
    }
}

fn check_batch(message_ids: &[Uuid]) -> Result<()> {
    if message_ids.len() > MAX_BATCH {
        return Err(StorageError::invalid_input(format!("At most {MAX_BATCH} messages change in one call.")));
    }

    Ok(())
}

fn name_key(name: &str) -> String {
    name.to_lowercase()
}

fn random_bits(id: Uuid) -> i64 {
    let (_, low) = id.as_u64_pair();
    (low & 0x3fff_ffff_ffff_ffff).cast_signed()
}
