use eggmail_core::ids;
use eggmail_mime::MimeMessage;
use eggmail_storage::records::{
    MailDestination, MailFlags, MailFolderRole, MailMessage, MailMessageKind, MailStoreResult, Mailbox,
    MailboxPermission,
};
use serde::Serialize;
use uuid::Uuid;

use super::access::{folders_of, full};
use super::attachments::{AttachmentAnswer, attachments_of};
use super::compose::{ComposeRequest, Purpose, compose};
use super::mailboxes::quota_of;
use super::sending::with_room_for_attachments;
use super::summaries::MessageSummary;
use crate::api::answers::{self, Answer};
use crate::api::background::run_where_it_fits;
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::sending::reserve;
use crate::api::{Api, BASE_PATH};
use crate::error::ServerError;
use crate::mailboxes::mail_content::{MailContent, Placement};

#[derive(Serialize)]
struct DraftAnswer {
    #[serde(flatten)]
    summary: MessageSummary,
    attachments: Vec<AttachmentAnswer>,
}

pub async fn create(call: Call) -> Answer {
    let draft = save(&call, None).await?;
    let mailbox_id = call.path_value("id");
    answers::created(&format!("{BASE_PATH}/mail/mailboxes/{mailbox_id}/messages/{}", draft.summary.id), &draft)
}

pub async fn replace(call: Call) -> Answer {
    let previous_id = call.path_id("messageId").ok_or_else(unknown_draft)?;
    answers::ok(&save(&call, Some(previous_id)).await?)
}

pub struct SavedDraft {
    pub message: Box<MailMessage>,
    pub attachments: Vec<AttachmentAnswer>,
}

async fn save(call: &Call, previous_id: Option<Uuid>) -> Result<DraftAnswer, ApiError> {
    let open = call.mailbox(MailboxPermission::Send).await?;
    if let Some(id) = previous_id {
        draft_of(&call.api, open.mailbox.id, id).await?;
    }

    let reservation = reserve(call)?;
    let request = call.read_message::<ComposeRequest>().await?.value;
    if request.draft_id.is_some() {
        let problem = "Save a draft again with PUT /mail/mailboxes/{id}/drafts/{messageId}.";
        return Err(ApiError::invalid("draftId", problem));
    }

    let _reservation = with_room_for_attachments(call, reservation, &request)?;
    let SavedDraft { message, attachments } = save_draft(&call.api, &open.mailbox, previous_id, request).await?;
    Ok(DraftAnswer { summary: MessageSummary::of(&message, call.api.clock.now()), attachments })
}

pub async fn draft_of(api: &Api, mailbox_id: Uuid, id: Uuid) -> Result<MailMessage, ApiError> {
    let is_draft = |message: &MailMessage| message.flags.contains(MailFlags::DRAFT);
    api.storage.mail.message(mailbox_id, id).await?.filter(is_draft).ok_or_else(unknown_draft)
}

pub async fn save_draft(
    api: &Api,
    mailbox: &Mailbox,
    previous_id: Option<Uuid>,
    request: ComposeRequest,
) -> Result<SavedDraft, ApiError> {
    let composed = compose(api, mailbox, request, Purpose::Draft).await?;
    let (raw, size) = (composed.content.clone(), composed.content.len());
    let read = move || {
        let attachments = attachments_of(&MimeMessage::parse(&raw));
        Ok((attachments, MailContent::read(raw)))
    };
    let (attachments, content) = run_where_it_fits(size, read).await?;
    folders_of(api, mailbox).await?;
    let now = api.clock.now();
    let placement = Placement {
        destination: MailDestination::Role(MailFolderRole::Drafts),
        kind: MailMessageKind::Draft,
        flags: MailFlags::SEEN | MailFlags::DRAFT,
        received_at: now,
    };
    let mut draft = content.for_mailbox(ids::new_id_at(now), mailbox, placement);
    draft.quota_bytes = Some(quota_of(api, mailbox));
    match api.mail_writer.replace_draft(previous_id, draft, now).await? {
        MailStoreResult::Stored(message) => Ok(SavedDraft { message, attachments }),
        MailStoreResult::OverQuota => Err(full()),
        _ => Err(ApiError::failed(ServerError::new("a mailbox has no folder for its drafts"))),
    }
}

pub fn unknown_draft() -> ApiError {
    ApiError::not_found("Draft not found. It may have been saved again, sent or deleted meanwhile.")
}
