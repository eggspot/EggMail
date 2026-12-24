use std::borrow::Cow;
use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::{EmailAddress, ids};
use eggmail_mime::builder::{CalendarBody, is_message_id};
use eggmail_mime::{ExtractedContent, Mailbox as Address, MessageAddresses, MessageBuilder, MimeMessage};
use eggmail_storage::records::{MailMessage, Mailbox};
use serde::Deserialize;
use uuid::Uuid;

use super::attachments::{self, ChosenAttachment, attachments_of};
use super::draft_state::{DraftOriginal, DraftState, HEADER, OriginalAction};
use crate::api::Api;
use crate::api::background::run_where_it_fits;
use crate::api::composer::{self, MAX_LINE_CHARS, builder_for, check_size, check_subject_text, without_empty};
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::json::Id;
use crate::api::query::parse_id;
use crate::api::text::{is_blank, is_longer_than};
use crate::mailboxes::html_text;
use crate::mailboxes::own_addresses::OwnAddresses;
use crate::mailboxes::sending::OriginalMail;

pub const RECEIPT_TO: &str = "Disposition-Notification-To";
const MAX_REFERENCES: usize = 50;
const MAX_DRAFT_RECIPIENT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ComposeRequest {
    pub from: Option<String>,
    pub to: Option<Vec<String>>,
    pub cc: Option<Vec<String>>,
    pub bcc: Option<Vec<String>>,
    pub subject: Option<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub attachments: Option<Vec<ChosenAttachment>>,
    pub original: Option<OriginalRequest>,
    pub draft_id: Option<Id>,
    #[serde(default)]
    pub asks_for_receipt: bool,
    #[serde(skip)]
    pub written_by_agent: Option<Uuid>,
    #[serde(skip)]
    pub calendar: Option<CalendarBody>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OriginalRequest {
    pub id: Id,
    pub action: OriginalAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Draft,
    Sending,
}

#[derive(Debug)]
pub struct Composed {
    pub content: Bytes,
    pub recipients: Vec<EmailAddress>,
    pub original: Option<OriginalMail>,
}

struct Recipients {
    to: Vec<Address>,
    cc: Vec<Address>,
    bcc: Vec<Address>,
}

impl ComposeRequest {
    pub fn of_draft(id: Uuid, raw: &[u8]) -> Self {
        let message = MimeMessage::parse(raw);
        let content = ExtractedContent::extract(&message, usize::MAX);
        let sender = MessageAddresses::of(message.headers(), message.limits()).from.into_iter().next();
        let state = DraftState::of(message.headers(), message.limits());
        let attachments = attachments_of(&message).into_iter().map(|attachment| ChosenAttachment {
            message_id: Some(Id(id)),
            section: Some(attachment.section),
            ..ChosenAttachment::default()
        });
        Self {
            from: sender.map(|sender| sender.address),
            original: OriginalRequest::of_draft(&state),
            to: Some(state.to),
            cc: Some(state.cc),
            bcc: Some(state.bcc),
            subject: content.subject,
            text: content.text_body.map(Cow::into_owned),
            html: content.html_body.map(Cow::into_owned),
            attachments: Some(attachments.collect()),
            draft_id: None,
            asks_for_receipt: message.headers().first_named(RECEIPT_TO).is_some(),
            written_by_agent: None,
            calendar: None,
        }
    }

    pub fn has_attachments(&self) -> bool {
        self.attachments.as_ref().is_some_and(|attachments| !attachments.is_empty())
    }
}

impl OriginalRequest {
    pub fn of_draft(state: &DraftState) -> Option<Self> {
        let original = state.original.as_ref()?;
        Some(Self { id: Id(parse_id(&original.id)?), action: original.action })
    }
}

impl Recipients {
    fn of(texts: &DraftState, purpose: Purpose, max: usize, errors: &mut FieldErrors) -> Self {
        let mut read = |texts: &[String], field: &'static str| match purpose {
            Purpose::Sending => {
                let numbered = texts.iter().enumerate();
                numbered.filter_map(|(index, text)| recipient_to_send_to(text, field, index, errors)).collect()
            }
            Purpose::Draft => texts.iter().filter_map(|text| finished_recipient(text)).collect(),
        };
        let recipients = Self { to: read(&texts.to, "to"), cc: read(&texts.cc, "cc"), bcc: read(&texts.bcc, "bcc") };
        let written = texts.to.iter().chain(&texts.cc).chain(&texts.bcc);
        let count = written.clone().count();
        if count > max {
            errors.add("to", format!("At most {max} recipients are allowed in total (got {count})."));
        } else if purpose == Purpose::Sending && count == 0 {
            errors.add("to", "At least one recipient is required.");
        } else if purpose == Purpose::Draft && written.map(String::len).sum::<usize>() > MAX_DRAFT_RECIPIENT_BYTES {
            errors.add("to", "The recipients are too long to be kept in a draft.");
        }

        recipients
    }

    fn addresses(&self) -> Vec<EmailAddress> {
        self.to.iter().chain(&self.cc).chain(&self.bcc).filter_map(Address::address).cloned().collect()
    }
}

fn recipient_to_send_to(text: &str, field: &'static str, index: usize, errors: &mut FieldErrors) -> Option<Address> {
    let field = format!("{field}[{index}]");
    if is_unfinished(text) {
        errors.add(field, composer::INVALID_ADDRESS);
        return None;
    }

    composer::required_mailbox(Some(text), field, errors)
}

fn finished_recipient(text: &str) -> Option<Address> {
    if is_longer_than(text, MAX_LINE_CHARS) || is_unfinished(text) { None } else { Address::parse(text) }
}

fn is_unfinished(text: &str) -> bool {
    text.rfind('<').is_some_and(|start| !text[start..].contains('>'))
}

pub async fn compose(
    api: &Api,
    mailbox: &Mailbox,
    request: ComposeRequest,
    purpose: Purpose,
) -> Result<Composed, ApiError> {
    let mut errors = FieldErrors::default();
    let own = OwnAddresses::of(&api.storage.config, mailbox.id).await?;
    let from = sender_of(mailbox, &own, request.from.as_deref(), &mut errors)?;
    let subject = without_empty(request.subject);
    if let Some(subject) = &subject {
        check_subject_text(subject, &mut errors);
    }

    let original = match request.original {
        Some(OriginalRequest { id: Id(id), action }) => {
            let message = api.storage.mail.message(mailbox.id, id).await?;
            message.map(|message| (message, action))
        }
        None => None,
    };
    let state = DraftState {
        to: request.to.unwrap_or_default(),
        cc: request.cc.unwrap_or_default(),
        bcc: request.bcc.unwrap_or_default(),
        original: original.as_ref().map(|(message, action)| draft_original(message.id, *action)),
        agent_id: request.written_by_agent.map(ids::compact),
    };
    let recipients = Recipients::of(&state, purpose, api.settings().smtp.max_recipients, &mut errors);
    errors.check()?;

    let (text, html) = (without_empty(request.text), without_empty(request.html));
    let written = text.as_ref().map_or(0, String::len) + html.as_ref().map_or(0, String::len);
    check_size(written, api.settings())?;
    let attachments = attachments::load(api, mailbox.id, request.attachments.unwrap_or_default()).await?;
    let attached: usize = attachments.iter().map(|attachment| attachment.content().len()).sum();
    check_size(attached + written, api.settings())?;

    let addresses = recipients.addresses();
    let is_international = from.address().into_iter().chain(&addresses).any(EmailAddress::is_international);
    let mut builder = builder_for(from.domain(), is_international, api.settings(), Arc::clone(&api.clock));
    if purpose == Purpose::Draft {
        builder.add_header(HEADER, &state.to_header()).map_err(ApiError::failed)?;
    }

    if let Some((message, action)) = &original {
        add_to_conversation(&mut builder, message, *action);
    }

    if request.asks_for_receipt {
        let reader = from.address().map(|address| format!("<{address}>")).unwrap_or_default();
        builder.add_header(RECEIPT_TO, &reader).map_err(ApiError::failed)?;
    }

    builder.from = Some(from);
    builder.to = recipients.to;
    builder.cc = recipients.cc;
    builder.bcc = recipients.bcc;
    builder.include_bcc_header = true;
    builder.subject = subject;
    builder.attachments = attachments;
    builder.calendar = request.calendar;
    let settings = Arc::clone(&api.settings);
    let build = move || {
        builder.text_body = text.or_else(|| html.as_deref().map(html_text::text_of));
        builder.html_body = html;
        let content = builder.build().map_err(|error| ApiError::invalid("$", error.to_string()))?.content;
        check_size(content.len(), &settings.settings)?;
        Ok(Bytes::from(content))
    };
    let content = run_where_it_fits(attached + written, build).await?;
    let original = original.map(|(message, action)| OriginalMail { id: message.id, mark: action.mark() });
    Ok(Composed { content, recipients: addresses, original })
}

fn sender_of(
    mailbox: &Mailbox,
    own: &OwnAddresses,
    asked: Option<&str>,
    errors: &mut FieldErrors,
) -> Result<Address, ApiError> {
    let asked = asked.filter(|asked| !is_blank(Some(asked)));
    let address = match asked {
        None => Some(mailbox.address.as_str()),
        Some(asked) => finished_recipient(asked).and_then(|asked| own.find(asked.addr_spec())),
    };
    if address.is_none() {
        errors.add("from", "Must be the address of the mailbox or one of its aliases.");
    }

    Address::create(Some(&mailbox.display_name), address.unwrap_or(&mailbox.address)).map_err(ApiError::failed)
}

fn draft_original(id: Uuid, action: OriginalAction) -> DraftOriginal {
    DraftOriginal { id: ids::compact(id), action }
}

fn add_to_conversation(builder: &mut MessageBuilder, original: &MailMessage, action: OriginalAction) {
    let own_id = original.message_id_header.as_deref().filter(|id| is_message_id(id));
    let earlier = original.reference_ids.as_deref().or(original.in_reply_to.as_deref()).unwrap_or_default();
    let earlier: Vec<_> = earlier.split_whitespace().filter(|id| is_message_id(id) && Some(*id) != own_id).collect();
    let latest = &earlier[earlier.len().saturating_sub(MAX_REFERENCES)..];
    builder.references = latest.iter().copied().chain(own_id).map(str::to_owned).collect();
    if action == OriginalAction::Reply {
        builder.in_reply_to = own_id.map(str::to_owned);
    }
}
