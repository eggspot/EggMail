use std::time::Duration;

use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{MailUpload, MailboxPermission};
use http::header;
use serde::Serialize;

use super::attachments::MAX_FILE_NAME_CHARS;
use crate::api::BASE_PATH;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::downloads::{BINARY, is_media_type};
use crate::api::errors::ApiError;
use crate::api::sending::reserve;

const KEPT_FOR: Duration = Duration::from_hours(24);
const MAX_WAITING_BYTES: i64 = 200 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadAnswer {
    id: String,
    file_name: String,
    content_type: String,
    size: usize,
    expires_at: String,
}

pub async fn add(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let mut query = call.query();
    let file_name = query.text("fileName", MAX_FILE_NAME_CHARS);
    query.check()?;
    let file_name = file_name.ok_or_else(|| ApiError::invalid("fileName", "Name the file."))?;
    let _reservation = reserve(&call)?;
    let largest = usize::try_from(call.api.settings().smtp.max_message_size).unwrap_or(usize::MAX);
    let content = call.read_bytes(largest).await?;
    if content.is_empty() {
        return Err(ApiError::invalid("$", "The file is empty. Send its bytes as the body of the request."));
    }

    let (store, now) = (&call.api.storage.mail, call.api.clock.now());
    if store.upload_bytes(open.mailbox.id, now).await? + content.len() as i64 > MAX_WAITING_BYTES {
        let detail = "The mailbox has too many uploads that were not sent. Remove some, or wait a day.";
        return Err(ApiError::conflict(detail).reason("uploads_full"));
    }

    let content_type = call.headers().get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
    let content_type = content_type.and_then(|value| value.split(';').next()).unwrap_or_default();
    let content_type = Some(content_type.trim().to_ascii_lowercase()).filter(|content_type| is_media_type(content_type));
    let upload = MailUpload {
        mailbox_id: open.mailbox.id,
        id: ids::new_id_at(now),
        file_name,
        content_type: content_type.unwrap_or_else(|| BINARY.to_owned()),
        content: content.into(),
        created_at: now,
        expires_at: now + KEPT_FOR,
    };
    let answer = UploadAnswer {
        id: ids::compact(upload.id),
        file_name: upload.file_name.clone(),
        content_type: upload.content_type.clone(),
        size: upload.content.len(),
        expires_at: timestamps::iso_milliseconds(upload.expires_at),
    };
    store.add_upload(upload).await?;
    let mailbox_id = ids::compact(open.mailbox.id);
    answers::created(&format!("{BASE_PATH}/mail/mailboxes/{mailbox_id}/uploads/{}", answer.id), &answer)
}

pub async fn remove(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let unknown = || ApiError::not_found("Upload not found.");
    let id = call.path_id("uploadId").ok_or_else(unknown)?;
    if call.api.storage.mail.delete_upload(open.mailbox.id, id).await? {
        answers::no_content()
    } else {
        Err(unknown())
    }
}
