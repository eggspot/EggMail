use bytes::Bytes;
use eggmail_mime::builder::is_message_id;
use eggmail_mime::structure::find_part;
use eggmail_mime::{Attachment, AttachmentInfo, MessageStructure, MimeMessage};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::messages::raw_of;
use crate::api::Api;
use crate::api::background::run_where_it_fits;
use crate::api::composer::check_size;
use crate::api::downloads::{BINARY, is_media_type};
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::json::Id;
use crate::inbound::message_content::readable;

pub const MAX_FILE_NAME_CHARS: usize = 255;
const NAME_OF_A_MESSAGE: &str = "message.eml";
const UNNAMED: &str = "attachment";
const NO_UPLOAD: Problem = ("uploadId", "There is no such upload. It may have expired: upload the file again.");
const NO_MESSAGE: Problem = ("messageId", "The mailbox has no such message.");
const NO_SECTION: Problem = ("section", "The message has no such attachment.");
const NO_SOURCE: Problem = ("uploadId", "Name either an uploadId, or a messageId and the section of its attachment.");
const NO_CONTENT_ID: Problem = ("contentId", "A Content-ID without spaces, quotes or angle brackets.");

type Problem = (&'static str, &'static str);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentAnswer {
    pub section: String,
    pub file_name: Option<String>,
    pub content_type: String,
    pub size: usize,
    pub is_inline: bool,
    pub content_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChosenAttachment {
    pub upload_id: Option<Id>,
    pub message_id: Option<Id>,
    pub section: Option<String>,
    pub content_id: Option<String>,
    #[serde(skip)]
    pub new_file: Option<NewFile>,
}

#[derive(Debug, Clone)]
pub struct NewFile {
    pub name: String,
    pub content_type: String,
    pub content: Bytes,
}

struct OpenedMessage {
    id: Uuid,
    raw: Bytes,
}

pub fn attachments_of(message: &MimeMessage<'_>) -> Vec<AttachmentAnswer> {
    let structure = MessageStructure::of(message);
    let attachments = structure.attachments().map(|(part, attachment)| AttachmentAnswer {
        section: part.section.clone().unwrap_or_default(),
        file_name: attachment.file_name.as_deref().map(|name| readable(name, MAX_FILE_NAME_CHARS)),
        content_type: format!("{}/{}", part.media_type, part.subtype),
        size: attachment.size,
        is_inline: attachment.is_inline,
        content_id: part.content_id.as_deref().map(|id| id.trim_matches(['<', '>', ' ']).to_owned()),
    });
    attachments.collect()
}

pub async fn load(api: &Api, mailbox_id: Uuid, chosen: Vec<ChosenAttachment>) -> Result<Vec<Attachment>, ApiError> {
    let max_attachments = api.limits().max_attachments;
    if chosen.len() > max_attachments {
        return Err(ApiError::invalid("attachments", format!("At most {max_attachments} attachments.")));
    }

    let mut errors = FieldErrors::default();
    let mut attachments = Vec::with_capacity(chosen.len());
    let mut opened = None;
    let mut size = 0;
    for (index, chosen) in chosen.into_iter().enumerate() {
        match load_one(api, mailbox_id, chosen, &mut opened).await? {
            Ok(attachment) => {
                size += attachment.content().len();
                check_size(size, api.settings())?;
                attachments.push(attachment);
            }
            Err((member, problem)) => errors.add(format!("attachments[{index}].{member}"), problem),
        }
    }

    errors.check()?;
    Ok(attachments)
}

async fn load_one(
    api: &Api,
    mailbox_id: Uuid,
    chosen: ChosenAttachment,
    opened: &mut Option<OpenedMessage>,
) -> Result<Result<Attachment, Problem>, ApiError> {
    let ChosenAttachment { upload_id, message_id, section, content_id, new_file } = chosen;
    if content_id.as_deref().is_some_and(|id| !is_message_id(id)) {
        return Ok(Err(NO_CONTENT_ID));
    }

    if let Some(file) = new_file {
        return attachment(&file.name, &file.content_type, file.content.to_vec(), content_id).map(Ok);
    }

    match (upload_id, message_id, section) {
        (Some(Id(upload_id)), None, None) => {
            let upload = api.storage.mail.upload(mailbox_id, upload_id, api.clock.now()).await?;
            let Some(upload) = upload else {
                return Ok(Err(NO_UPLOAD));
            };
            attachment(&upload.file_name, &upload.content_type, upload.content, content_id).map(Ok)
        }
        (None, Some(Id(message_id)), Some(section)) => {
            let raw = match opened {
                Some(message) if message.id == message_id => message.raw.clone(),
                _ => match raw_of(api, mailbox_id, message_id).await? {
                    Some(raw) => raw,
                    None => return Ok(Err(NO_MESSAGE)),
                },
            };
            *opened = Some(OpenedMessage { id: message_id, raw: raw.clone() });
            let copy = run_where_it_fits(raw.len(), move || copy_of_part(&raw, &section, content_id)).await?;
            Ok(copy.ok_or(NO_SECTION))
        }
        _ => Ok(Err(NO_SOURCE)),
    }
}

fn copy_of_part(raw: &[u8], section: &str, content_id: Option<String>) -> Result<Option<Attachment>, ApiError> {
    let message = MimeMessage::parse(raw);
    let Some(part) = find_part(&message, section).filter(|part| !part.is_multipart()) else {
        return Ok(None);
    };
    let info = AttachmentInfo::of(part);
    let unnamed = if part.is_embedded_message() { NAME_OF_A_MESSAGE } else { UNNAMED };
    let file_name = info.file_name.as_deref().unwrap_or(unnamed);
    let own_id = info.content_id.filter(|id| info.is_inline && is_message_id(id));
    let content = part.decoded_body().into_owned();
    attachment(file_name, &info.content_type, content, content_id.or(own_id)).map(Some)
}

fn attachment(
    file_name: &str,
    content_type: &str,
    content: Vec<u8>,
    content_id: Option<String>,
) -> Result<Attachment, ApiError> {
    let file_name = readable(file_name, MAX_FILE_NAME_CHARS);
    let attachment = Attachment::new(&file_name, usable_content_type(content_type), content);
    let mut attachment = attachment.map_err(ApiError::failed)?;
    attachment.is_inline = content_id.is_some();
    attachment.content_id = content_id;
    Ok(attachment)
}

fn usable_content_type(claimed: &str) -> &str {
    let holds_parts = ["multipart/", "message/"].iter().any(|start| claimed.starts_with(start));
    let is_usable = !holds_parts && is_media_type(claimed) && Attachment::new(UNNAMED, claimed, Vec::new()).is_ok();
    if is_usable { claimed } else { BINARY }
}
