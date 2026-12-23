use eggmail_core::ids;
use eggmail_mime::MimeMessage;
use eggmail_storage::records::{
    MailDestination, MailFlags, MailFolderRole, MailMessage, MailMessageKind, MailStoreResult, MailboxPermission,
};
use serde::Serialize;
use uuid::Uuid;

use super::access::{folders_of, full};
use super::attachments::{AttachmentAnswer, attachments_of};
use super::compose::{ComposeRequest, Purpose, compose};
use super::mailboxes::quota_of;
use super::sending::with_room_for_attachments;
use super::summaries::MessageSummary;
use crate::api::BASE_PATH;
use crate::api::answers::{self, Answer};
use crate::api::background::run_where_it_fits;
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::sending::reserve;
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

async fn save(call: &Call, previous_id: Option<Uuid>) -> Result<DraftAnswer, ApiError> {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let (mailbox, store) = (&open.mailbox, &call.api.storage.mail);
    if let Some(id) = previous_id {
        let is_draft = |message: &MailMessage| message.flags.contains(MailFlags::DRAFT);
        store.message(mailbox.id, id).await?.filter(is_draft).ok_or_else(unknown_draft)?;
    }

    let reservation = reserve(call)?;
    let request = call.read_message::<ComposeRequest>().await?.value;
    if request.draft_id.is_some() {
        let problem = "Save a draft again with PUT /mail/mailboxes/{id}/drafts/{messageId}.";
        return Err(ApiError::invalid("draftId", problem));
    }

    let _reservation = with_room_for_attachments(call, reservation, &request)?;
    let composed = compose(&call.api, mailbox, request, Purpose::Draft).await?;
    let (raw, size) = (composed.content.clone(), composed.content.len());
    let read = move || {
        let attachments = attachments_of(&MimeMessage::parse(&raw));
        Ok((attachments, MailContent::read(raw)))
    };
    let (attachments, content) = run_where_it_fits(size, read).await?;
    folders_of(&call.api, mailbox).await?;
    let now = call.api.clock.now();
    let placement = Placement {
        destination: MailDestination::Role(MailFolderRole::Drafts),
        kind: MailMessageKind::Draft,
        flags: MailFlags::SEEN | MailFlags::DRAFT,
        received_at: now,
    };
    let mut draft = content.for_mailbox(ids::new_id_at(now), mailbox, placement);
    draft.quota_bytes = Some(quota_of(&call.api, mailbox));
    match call.api.mail_writer.replace_draft(previous_id, draft, now).await? {
        MailStoreResult::Stored(draft) => Ok(DraftAnswer { summary: MessageSummary::of(&draft, now), attachments }),
        MailStoreResult::OverQuota => Err(full()),
        _ => Err(ApiError::failed(ServerError::new("a mailbox has no folder for its drafts"))),
    }
}

fn unknown_draft() -> ApiError {
    ApiError::not_found("Draft not found. It may have been saved again, sent or deleted meanwhile.")
}
