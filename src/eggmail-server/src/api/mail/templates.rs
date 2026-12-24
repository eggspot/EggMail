use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{MailTemplate, MailboxPermission};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::OpenMailbox;
use crate::api::BASE_PATH;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::text::{has_unsafe_character, is_longer_than, is_name};

const MOST_TEMPLATES: usize = 100;
const LONGEST_NAME: usize = 100;
const LONGEST_SUBJECT: usize = 500;
const LONGEST_HTML: usize = 100_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TemplateRequest {
    name: String,
    #[serde(default)]
    subject: String,
    #[serde(default)]
    html: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TemplateAnswer {
    id: String,
    name: String,
    subject: String,
    html: String,
    changed_at: String,
}

pub async fn list(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let templates = call.api.storage.mail.templates(open.mailbox.id).await?;
    answers::ok(&Listing { items: templates.into_iter().map(template_answer).collect(), next_cursor: None })
}

pub async fn create(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let request = call.read().await?;
    if call.api.storage.mail.templates(open.mailbox.id).await?.len() >= MOST_TEMPLATES {
        return Err(ApiError::conflict(format!("At most {MOST_TEMPLATES} templates.")).reason("too_many_templates"));
    }

    let template = save(&call, &open, ids::new_id_at(call.api.clock.now()), request).await?;
    let mailbox_id = ids::compact(open.mailbox.id);
    let location = format!("{BASE_PATH}/mail/mailboxes/{mailbox_id}/templates/{}", template.id);
    answers::created(&location, &template)
}

pub async fn replace(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let id = call.path_id("templateId").ok_or_else(unknown_template)?;
    let templates = call.api.storage.mail.templates(open.mailbox.id).await?;
    if !templates.iter().any(|template| template.id == id) {
        return Err(unknown_template());
    }

    answers::ok(&save(&call, &open, id, call.read().await?).await?)
}

pub async fn remove(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let id = call.path_id("templateId").ok_or_else(unknown_template)?;
    if !call.api.storage.mail.delete_template(open.mailbox.id, id).await? {
        return Err(unknown_template());
    }

    answers::no_content()
}

async fn save(
    call: &Call,
    open: &OpenMailbox,
    id: Uuid,
    request: TemplateRequest,
) -> Result<TemplateAnswer, ApiError> {
    let mut errors = FieldErrors::default();
    let name = request.name.trim();
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Use 1 to {LONGEST_NAME} characters without control characters."));
    }

    if is_longer_than(&request.subject, LONGEST_SUBJECT) || has_unsafe_character(&request.subject) {
        errors.add("subject", format!("At most {LONGEST_SUBJECT} characters on one line."));
    }

    if is_longer_than(&request.html, LONGEST_HTML) || request.html.contains('\0') {
        errors.add("html", format!("At most {LONGEST_HTML} characters, without NUL."));
    }

    errors.check()?;
    let template = MailTemplate {
        mailbox_id: open.mailbox.id,
        id,
        name: name.to_owned(),
        subject: request.subject,
        html: request.html,
        changed_at: call.api.clock.now(),
    };
    call.api.storage.mail.set_template(&template).await?;
    Ok(template_answer(template))
}

fn template_answer(template: MailTemplate) -> TemplateAnswer {
    TemplateAnswer {
        id: ids::compact(template.id),
        name: template.name,
        subject: template.subject,
        html: template.html,
        changed_at: timestamps::iso_milliseconds(template.changed_at),
    }
}

fn unknown_template() -> ApiError {
    ApiError::not_found("Template not found.")
}
