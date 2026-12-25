use std::collections::BTreeSet;

use eggmail_core::{ids, timestamps};
use eggmail_mcp::tools::OrganizeMessages;
use eggmail_storage::records::{MailFlags, MailLabel, MailUpdate, Mailbox, MailboxPermission};
use serde::Serialize;
use uuid::Uuid;

use super::{AgentCall, ToolAnswer, told};
use crate::api::errors::ApiError;
use crate::api::mail::later::{later_time, put_off};
use crate::api::mail::organizing::{apply, is_timed};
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
        let labels = self.api.storage.mail.labels(open.mailbox.id).await?;
        let add_keywords = keywords_named(&labels, arguments.add_labels, "add_labels")?;
        let remove_keywords = keywords_named(&labels, arguments.remove_labels, "remove_labels")?;
        let now = self.api.clock.now();
        let snooze_until = arguments.snooze_until.as_deref().map(str::trim).filter(|text| !text.is_empty());
        let snooze_until = snooze_until.map(|text| later_time(text, "snooze_until", now)).transpose()?;
        if snooze_until.is_some() && move_to_folder_id.is_some() {
            return Err(ApiError::invalid("snooze_until", "Either put the messages off or move them, not both."));
        }

        let update =
            MailUpdate { set, clear, move_to_folder_id, add_keywords, remove_keywords, ..MailUpdate::default() };
        let is_update = update != MailUpdate::default();
        if !is_update && snooze_until.is_none() {
            let problem = "Say what to change: read, flagged, move_to, add_labels, remove_labels or snooze_until.";
            return Err(ApiError::invalid("read", problem));
        }

        let mut changed = BTreeSet::new();
        if is_update {
            let messages = apply(self.api, open.mailbox.id, &ids, update).await?;
            changed.extend(messages.iter().map(|changed| changed.message.id));
        }

        if let Some(until) = snooze_until {
            self.note.text("snooze_until", &timestamps::iso_milliseconds(until));
            let timers = put_off(self.api, &open, &ids, until).await?;
            changed.extend(timers.iter().map(|timer| timer.message_id));
        }

        told(&OrganizedAnswer { changed: changed.into_iter().map(ids::compact).collect() })
    }

    async fn target_folder(&mut self, mailbox: &Mailbox, name: &str) -> Result<Uuid, ApiError> {
        self.note.text("move_to", name);
        let folder_id = folder_named(self.api, mailbox, name).await?.ok_or_else(|| {
            ApiError::invalid("move_to", "The mailbox has no such folder. list_mailboxes names all folders.")
        })?;
        if is_timed(self.api, mailbox, folder_id).await? {
            return Err(ApiError::invalid("move_to", "Mail comes into this folder with a time: use snooze_until."));
        }

        Ok(folder_id)
    }
}

fn keywords_named(
    labels: &[MailLabel],
    names: Option<Vec<String>>,
    field: &'static str,
) -> Result<Vec<String>, ApiError> {
    let keyword_of = |name: String| {
        let wanted = name.trim().to_lowercase();
        let label = labels.iter().find(|label| label.name.to_lowercase() == wanted);
        label
            .map(|label| label.keyword.clone())
            .ok_or_else(|| ApiError::invalid(field, "The mailbox has no such label. list_mailboxes names all labels."))
    };
    names.unwrap_or_default().into_iter().map(keyword_of).collect()
}

fn message_ids(texts: &[String]) -> Result<Vec<Uuid>, ApiError> {
    let ids: Option<Vec<_>> = texts.iter().map(|text| parse_id(text.trim())).collect();
    let mut ids =
        ids.ok_or_else(|| ApiError::invalid("message_ids", "Give each id exactly as an earlier answer had it."))?;
    ids.sort_unstable();
    ids.dedup();
    if (1..=MAX_MESSAGES).contains(&ids.len()) {
        Ok(ids)
    } else {
        Err(ApiError::invalid("message_ids", format!("Name 1 to {MAX_MESSAGES} messages.")))
    }
}
