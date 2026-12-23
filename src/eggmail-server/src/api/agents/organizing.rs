use eggmail_core::ids;
use eggmail_mcp::tools::OrganizeMessages;
use eggmail_storage::records::{MailFlags, MailUpdate, Mailbox, MailboxPermission};
use serde::Serialize;
use uuid::Uuid;

use super::{AgentCall, ToolAnswer, told};
use crate::api::errors::ApiError;
use crate::api::mail::organizing::apply;
use crate::api::mail::search::folder_named;
use crate::api::query::parse_id;

const MAX_MESSAGES: usize = 200;

#[derive(Serialize)]
struct OrganizedAnswer {
    changed: Vec<String>,
}

impl AgentCall<'_> {
    pub(super) async fn organize_messages(&mut self, arguments: OrganizeMessages) -> ToolAnswer {
        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Send).await?;
        let ids = message_ids(&arguments.message_ids)?;
        self.note.count("messages", ids.len());
        let (mut set, mut clear) = (MailFlags::NONE, MailFlags::NONE);
        for (flag, is_set) in [(MailFlags::SEEN, arguments.read), (MailFlags::FLAGGED, arguments.flagged)] {
            match is_set {
                Some(true) => set |= flag,
                Some(false) => clear |= flag,
                None => {}
            }
        }

        let move_to_folder_id = match arguments.move_to.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(name) => Some(self.target_folder(&open.mailbox, name).await?),
        };
        let update = MailUpdate { set, clear, move_to_folder_id, ..MailUpdate::default() };
        if update == MailUpdate::default() {
            return Err(ApiError::invalid("read", "Say what to change: read, flagged or move_to."));
        }

        let changed = apply(self.api, open.mailbox.id, &ids, update).await?;
        told(&OrganizedAnswer { changed: changed.iter().map(|changed| ids::compact(changed.message.id)).collect() })
    }

    async fn target_folder(&mut self, mailbox: &Mailbox, name: &str) -> Result<Uuid, ApiError> {
        self.note.text("move_to", name);
        let folder_id = folder_named(self.api, mailbox, name).await?;
        folder_id.ok_or_else(|| {
            ApiError::invalid("move_to", "The mailbox has no such folder. list_mailboxes names all folders.")
        })
    }
}

fn message_ids(texts: &[String]) -> Result<Vec<Uuid>, ApiError> {
    let ids: Option<Vec<_>> = texts.iter().map(|text| parse_id(text.trim())).collect();
    let mut ids = ids.ok_or_else(|| {
        ApiError::invalid("message_ids", "Give each id exactly as an earlier answer had it.")
    })?;
    ids.sort_unstable();
    ids.dedup();
    if (1..=MAX_MESSAGES).contains(&ids.len()) {
        Ok(ids)
    } else {
        Err(ApiError::invalid("message_ids", format!("Name 1 to {MAX_MESSAGES} messages.")))
    }
}
