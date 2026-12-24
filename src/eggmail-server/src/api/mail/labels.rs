use std::collections::HashSet;

use eggmail_core::ids;
use eggmail_storage::records::{MailLabel, MailQuery, MailUpdate, Mailbox, MailboxPermission};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::OpenMailbox;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH};

pub const COLORS: [&str; 9] = ["gray", "red", "orange", "yellow", "green", "teal", "blue", "purple", "pink"];
const MOST_LABELS: usize = 100;
const LONGEST_NAME: usize = 50;
const LONGEST_KEYWORD_PART: usize = 40;
const KEYWORD_START: &str = "label-";
const CLEARED_AT_ONCE: usize = 200;
const MOST_CLEARINGS: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LabelRequest {
    name: Option<String>,
    color: Option<String>,
}

#[derive(Serialize)]
struct LabelAnswer {
    id: String,
    name: String,
    color: String,
    keyword: String,
}

pub async fn list(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let labels = call.api.storage.mail.labels(open.mailbox.id).await?;
    answers::ok(&Listing { items: labels.into_iter().map(label_answer).collect(), next_cursor: None })
}

pub async fn create(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let request: LabelRequest = call.read().await?;
    let labels = call.api.storage.mail.labels(open.mailbox.id).await?;
    if labels.len() >= MOST_LABELS {
        return Err(ApiError::conflict(format!("At most {MOST_LABELS} labels.")).reason("too_many_labels"));
    }

    let id = ids::new_id_at(call.api.clock.now());
    let blank = MailLabel {
        mailbox_id: open.mailbox.id,
        id,
        name: String::new(),
        color: COLORS[0].to_owned(),
        keyword: String::new(),
    };
    let name = request.name.clone().unwrap_or_default();
    let mut label = checked(blank, LabelRequest { name: Some(name), ..request }, &labels)?;
    label.keyword = keyword_for(&label, &labels);
    call.api.storage.mail.set_label(&label).await?;
    let mailbox_id = ids::compact(open.mailbox.id);
    let location = format!("{BASE_PATH}/mail/mailboxes/{mailbox_id}/labels/{}", ids::compact(id));
    answers::created(&location, &label_answer(label))
}

pub async fn change(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let (label, labels) = find(&call, &open).await?;
    let request: LabelRequest = call.read().await?;
    let label = checked(label, request, &labels)?;
    call.api.storage.mail.set_label(&label).await?;
    answers::ok(&label_answer(label))
}

pub async fn remove(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let (label, _) = find(&call, &open).await?;
    take_from_messages(&call.api, &open.mailbox, &label).await?;
    call.api.storage.mail.delete_label(open.mailbox.id, label.id).await?;
    answers::no_content()
}

async fn find(call: &Call, open: &OpenMailbox) -> Result<(MailLabel, Vec<MailLabel>), ApiError> {
    let unknown = || ApiError::not_found("Label not found.");
    let id = call.path_id("labelId").ok_or_else(unknown)?;
    let labels = call.api.storage.mail.labels(open.mailbox.id).await?;
    let label = labels.iter().find(|label| label.id == id).cloned().ok_or_else(unknown)?;
    Ok((label, labels))
}

fn checked(mut label: MailLabel, request: LabelRequest, labels: &[MailLabel]) -> Result<MailLabel, ApiError> {
    let mut errors = FieldErrors::default();
    if let Some(name) = request.name {
        label.name = name.trim().to_owned();
        if !is_name(&label.name, LONGEST_NAME) {
            errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
        }
    }

    if let Some(color) = request.color {
        if !COLORS.contains(&color.as_str()) {
            errors.add("color", format!("Must be one of: {}.", COLORS.join(", ")));
        }

        label.color = color;
    }

    errors.check()?;
    let is_same = |other: &MailLabel| other.id != label.id && other.name.to_lowercase() == label.name.to_lowercase();
    if labels.iter().any(is_same) {
        return Err(ApiError::conflict("The mailbox already has a label with this name.").reason("name_taken"));
    }

    Ok(label)
}

fn keyword_for(label: &MailLabel, labels: &[MailLabel]) -> String {
    let taken: HashSet<&str> = labels.iter().map(|label| label.keyword.as_str()).collect();
    let words = label.name.to_lowercase();
    let words = words.split(|character: char| !character.is_ascii_alphanumeric()).filter(|word| !word.is_empty());
    let mut readable = words.collect::<Vec<_>>().join("-");
    readable.truncate(LONGEST_KEYWORD_PART);
    let keyword = format!("{KEYWORD_START}{}", readable.trim_end_matches('-'));
    if keyword.len() > KEYWORD_START.len() && label.name.is_ascii() && !taken.contains(keyword.as_str()) {
        keyword
    } else {
        format!("{KEYWORD_START}{}", ids::compact(label.id))
    }
}

async fn take_from_messages(api: &Api, mailbox: &Mailbox, label: &MailLabel) -> Result<(), ApiError> {
    let store = &api.storage.mail;
    let query = MailQuery {
        keyword: Some(label.keyword.clone()),
        includes_discarded: true,
        limit: CLEARED_AT_ONCE,
        ..MailQuery::default()
    };
    for _ in 0..MOST_CLEARINGS {
        let found: Vec<Uuid> = store.search(mailbox.id, &query).await?.items.iter().map(|message| message.id).collect();
        if found.is_empty() {
            return Ok(());
        }

        let update = MailUpdate { remove_keywords: vec![label.keyword.clone()], ..MailUpdate::default() };
        store.update(mailbox.id, &found, update, api.clock.now()).await?;
    }

    Err(ApiError::conflict("The label is on very many messages. Delete it again to go on.").reason("not_finished"))
}

fn label_answer(label: MailLabel) -> LabelAnswer {
    LabelAnswer { id: ids::compact(label.id), name: label.name, color: label.color, keyword: label.keyword }
}

#[cfg(test)]
mod tests;
