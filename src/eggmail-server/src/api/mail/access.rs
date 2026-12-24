use eggmail_storage::records::{MailFolder, Mailbox, MailboxPermission, MailboxStatus};
use uuid::Uuid;

use crate::api::Api;
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::ApiError;

pub struct OpenMailbox {
    pub person: Person,
    pub mailbox: Mailbox,
    pub permission: MailboxPermission,
}

impl Call {
    pub async fn mailbox(&self, needed: MailboxPermission) -> Result<OpenMailbox, ApiError> {
        let person = self.person().await?;
        let id = self.path_id("id").ok_or_else(unknown_mailbox)?;
        OpenMailbox::of(&self.api, person, id, needed).await
    }
}

impl OpenMailbox {
    pub async fn of(api: &Api, person: Person, id: Uuid, needed: MailboxPermission) -> Result<Self, ApiError> {
        let config = &api.storage.config;
        let is_there =
            |mailbox: &Mailbox| mailbox.tenant_id == person.tenant.id && mailbox.status != MailboxStatus::Deleted;
        let mailbox = config.mailbox(id).await?.filter(is_there).ok_or_else(unknown_mailbox)?;
        let permission = config.mailbox_permission(id, person.user_id).await?.ok_or_else(unknown_mailbox)?;
        if !permission.includes(needed) {
            let detail =
                format!("This needs the '{}' permission for the mailbox, not '{}'.", needed.name(), permission.name());
            return Err(ApiError::forbidden(detail).reason("permission_missing"));
        }

        if needed != MailboxPermission::Read {
            if mailbox.status == MailboxStatus::Suspended {
                return Err(suspended());
            }

            if !api.mail_gate.is_open() {
                return Err(ApiError::not_ready(
                    "The mailbox can be read, but not changed: the storage of the server is being switched.",
                ));
            }
        }

        Ok(Self { person, mailbox, permission })
    }
}

pub fn suspended() -> ApiError {
    ApiError::conflict("The mailbox is suspended: its mail can be read, nothing else.").reason("mailbox_suspended")
}

pub fn full() -> ApiError {
    ApiError::conflict("The mailbox is full. Delete mail, or ask for more space.").reason("mailbox_full")
}

pub fn unknown_mailbox() -> ApiError {
    ApiError::not_found("Mailbox not found.")
}

pub async fn folders_of(api: &Api, mailbox: &Mailbox) -> Result<Vec<MailFolder>, ApiError> {
    let store = &api.storage.mail;
    let folders = store.folders(mailbox.id).await?;
    if !folders.is_empty() {
        return Ok(folders);
    }

    store.ensure_mailbox(mailbox.tenant_id, mailbox.id, api.clock.now()).await?;
    Ok(store.folders(mailbox.id).await?)
}
