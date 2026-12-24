use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{MailFolderRole, MailRule, MailboxPermission};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::{OpenMailbox, folders_of};
use super::filters::check_targets;
use crate::api::BASE_PATH;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::query::parse_id;
use crate::api::text::is_name;
use crate::mail_rules::{PersonalAction, PersonalRule};

const MOST_RULES: usize = 100;
const LONGEST_NAME: usize = 100;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RuleRequest {
    name: String,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default)]
    order: i64,
    rule: PersonalRule,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleAnswer {
    id: String,
    name: String,
    enabled: bool,
    order: i64,
    rule: serde_json::Value,
    changed_at: String,
}

fn yes() -> bool {
    true
}

pub async fn list(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let rules = call.api.storage.mail.rules(open.mailbox.id).await?;
    answers::ok(&Listing { items: rules.into_iter().map(rule_answer).collect(), next_cursor: None })
}

pub async fn create(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Manage).await?;
    let request: RuleRequest = call.read().await?;
    if call.api.storage.mail.rules(open.mailbox.id).await?.len() >= MOST_RULES {
        return Err(ApiError::conflict(format!("At most {MOST_RULES} rules.")).reason("too_many_rules"));
    }

    let rule = save(&call, &open, ids::new_id_at(call.api.clock.now()), request).await?;
    let mailbox_id = ids::compact(open.mailbox.id);
    let location = format!("{BASE_PATH}/mail/mailboxes/{mailbox_id}/rules/{}", ids::compact(rule.id));
    answers::created(&location, &rule_answer(rule))
}

pub async fn replace(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Manage).await?;
    let current = find(&call, &open).await?;
    let request: RuleRequest = call.read().await?;
    answers::ok(&rule_answer(save(&call, &open, current.id, request).await?))
}

pub async fn remove(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Manage).await?;
    let rule = find(&call, &open).await?;
    call.api.storage.mail.delete_rule(open.mailbox.id, rule.id).await?;
    note_mailbox(&call, &open);
    answers::no_content()
}

async fn find(call: &Call, open: &OpenMailbox) -> Result<MailRule, ApiError> {
    let unknown = || ApiError::not_found("Rule not found.");
    let id = call.path_id("ruleId").ok_or_else(unknown)?;
    let rules = call.api.storage.mail.rules(open.mailbox.id).await?;
    rules.into_iter().find(|rule| rule.id == id).ok_or_else(unknown)
}

async fn save(call: &Call, open: &OpenMailbox, id: Uuid, request: RuleRequest) -> Result<MailRule, ApiError> {
    let mut errors = FieldErrors::default();
    let name = request.name.trim();
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
    }

    let folders = folders_of(&call.api, &open.mailbox).await?;
    let labels = call.api.storage.mail.labels(open.mailbox.id).await?;
    let has_folder = |id: &str| {
        let is_usable = |role| !matches!(role, MailFolderRole::Drafts | MailFolderRole::Scheduled);
        folders.iter().any(|folder| Some(folder.id) == parse_id(id) && is_usable(folder.role))
    };
    let has_label = |id: &str| labels.iter().any(|label| Some(label.id) == parse_id(id));
    let action_problem = |action: &PersonalAction| match action {
        PersonalAction::MoveTo { folder_id } if !has_folder(folder_id) => {
            Some("The mailbox has no such folder, or mail cannot be moved there.".to_owned())
        }
        PersonalAction::Label { label_id } if !has_label(label_id) => {
            Some("The mailbox has no such label.".to_owned())
        }
        _ => action.problem(),
    };
    if let Some(problem) = request.rule.problem(true, action_problem) {
        errors.add("rule", problem);
    }

    errors.check()?;
    for action in &request.rule.actions {
        if let PersonalAction::Forward { addresses } = action {
            check_targets(call, open, addresses).await?;
        }
    }

    let rule = MailRule {
        mailbox_id: open.mailbox.id,
        id,
        order: request.order,
        name: name.to_owned(),
        enabled: request.enabled,
        rule_json: serde_json::to_string(&request.rule).map_err(ApiError::failed)?,
        changed_at: call.api.clock.now(),
    };
    call.api.storage.mail.set_rule(&rule).await?;
    note_mailbox(call, open);
    call.note_detail("rule", name);
    Ok(rule)
}

pub fn note_mailbox(call: &Call, open: &OpenMailbox) {
    call.note_object(&open.mailbox.address);
}

fn rule_answer(rule: MailRule) -> RuleAnswer {
    RuleAnswer {
        id: ids::compact(rule.id),
        name: rule.name,
        enabled: rule.enabled,
        order: rule.order,
        rule: serde_json::from_str(&rule.rule_json).unwrap_or_default(),
        changed_at: timestamps::iso_milliseconds(rule.changed_at),
    }
}
