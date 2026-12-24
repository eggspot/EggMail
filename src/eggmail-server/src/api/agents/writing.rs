use aws_lc_rs::digest::{SHA256, digest};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use eggmail_core::log::LogLevel;
use eggmail_core::{EmailAddress, hex, ids};
use eggmail_mcp::JsonObject;
use eggmail_mcp::tools::{CreateDraft, FileToAttach, Reply, ReplyAction, SendMessage};
use eggmail_mime::{AddressEntry, MimeMessage};
use eggmail_storage::StorageErrorKind;
use eggmail_storage::records::{
    AgentRecipientRule, AgentSendMode, IdempotencyKey, MailApproval, MailApprovalState, MailFlags, MailMessage,
    Mailbox, MailboxPermission, Tenant,
};
use eggmail_webhooks::events::{self, NotifiedUser, RequestedApproval};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use super::reading::{required_id, subject_of, written_address};
use super::{AgentCall, ToolAnswer, told};
use crate::api::errors::{ApiError, ErrorCode};
use crate::api::json::Id;
use crate::api::mail::access::OpenMailbox;
use crate::api::mail::attachments::{ChosenAttachment, MAX_FILE_NAME_CHARS, NewFile};
use crate::api::mail::compose::{ComposeRequest, OriginalRequest, Purpose, compose};
use crate::api::mail::draft_state::{DraftState, OriginalAction};
use crate::api::mail::drafts::{SavedDraft, draft_of, save_draft};
use crate::api::mail::messages::raw_of;
use crate::api::mail::sending::{refused, until_next_day};
use crate::api::mail::summaries::addresses_of;
use crate::api::query::parse_id;
use crate::api::send_budget::Reservation;
use crate::api::sending::MAILBOX_KEY_PREFIX;
use crate::api::text::is_longer_than;
use crate::api::{Api, LOG_SOURCE};
use crate::mailboxes::own_addresses::{OwnAddresses, comparable};
use crate::mailboxes::sending::{MailSendError, MailSent, OutgoingMail};

const LONGEST_KEY: usize = 255;
const REPLY_MARK: &str = "Re: ";
const DRAFT_SAVED: &str = "Saved as a draft. The owner can check and send it in the webmail. Nothing was sent.";
const WAITING: &str =
    "The message waits for the owner's approval in the webmail. Nothing was sent yet. Do not send it again.";
const SENT: &str = "The message was sent.";
const SENT_BEFORE: &str = "This message was already sent by an earlier call with the same key. It was not sent again.";
const KEY_OF_ANOTHER_MESSAGE: &str =
    "This idempotency_key was already used for a different message. Nothing was sent. Use a new key.";
const DECLINED: &str = "The owner looked at this message and decided not to send it.";

#[derive(Serialize)]
struct WrittenAnswer {
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    draft_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    note: &'static str,
}

struct Delivery {
    open: OpenMailbox,
    request: ComposeRequest,
    key: Option<String>,
    fingerprint: String,
}

pub(super) fn fingerprint_of(arguments: &JsonObject) -> String {
    let text = serde_json::to_vec(arguments).unwrap_or_default();
    format!("agent\n{}", hex::encode(digest(&SHA256, &text).as_ref()))
}

impl AgentCall<'_> {
    pub(super) async fn create_draft(&mut self, arguments: CreateDraft) -> ToolAnswer {
        self.note_message(&arguments.to, arguments.subject.as_deref());
        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Send).await?;
        let previous = match arguments.draft_id.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(id) => Some(self.own_draft(&open.mailbox, required_id("draft_id", Some(id))?).await?),
        };
        let request = ComposeRequest {
            to: Some(arguments.to),
            cc: Some(arguments.cc),
            bcc: Some(arguments.bcc),
            subject: arguments.subject,
            text: arguments.text,
            html: arguments.html,
            attachments: Some(chosen(arguments.attachments)?),
            original: previous.as_ref().and_then(|(_, original)| *original),
            ..ComposeRequest::default()
        };
        self.save(&open.mailbox, previous.map(|(id, _)| id), request).await
    }

    pub(super) async fn send_message(&mut self, arguments: SendMessage, fingerprint: String) -> ToolAnswer {
        self.note_message(&arguments.to, arguments.subject.as_deref());
        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Send).await?;
        let request = ComposeRequest {
            to: Some(arguments.to),
            cc: Some(arguments.cc),
            bcc: Some(arguments.bcc),
            subject: arguments.subject,
            text: arguments.text,
            html: arguments.html,
            attachments: Some(chosen(arguments.attachments)?),
            ..ComposeRequest::default()
        };
        self.deliver(Delivery { open, request, key: arguments.idempotency_key, fingerprint }).await
    }

    pub(super) async fn reply(&mut self, arguments: Reply, fingerprint: String) -> ToolAnswer {
        match arguments.action {
            ReplyAction::Draft => self.caller.check_drafts()?,
            ReplyAction::Send => self.caller.check_sending()?,
        }

        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Send).await?;
        let id = required_id("message_id", arguments.message_id.as_deref())?;
        let message = self.api.storage.mail.message(open.mailbox.id, id).await?;
        let message = message.filter(|message| !message.flags.contains(MailFlags::DRAFT));
        let message = message.ok_or_else(|| ApiError::invalid("message_id", "The mailbox has no such message."))?;
        let own = OwnAddresses::of(&self.api.storage.config, open.mailbox.id).await?;
        let recipients = ReplyRecipients::of(&message, &own, arguments.reply_all);
        let subject = reply_subject(&subject_of(&message));
        self.note_message(&recipients.to, Some(&subject));
        if recipients.to.is_empty() {
            return Err(ApiError::invalid("message_id", "The message names nobody who could be answered."));
        }

        let request = ComposeRequest {
            from: recipients.from,
            to: Some(recipients.to),
            cc: Some(recipients.cc),
            subject: Some(subject),
            text: arguments.text,
            html: arguments.html,
            attachments: Some(chosen(arguments.attachments)?),
            original: Some(OriginalRequest { id: Id(id), action: OriginalAction::Reply }),
            ..ComposeRequest::default()
        };
        match arguments.action {
            ReplyAction::Draft => self.save(&open.mailbox, None, request).await,
            ReplyAction::Send => {
                self.deliver(Delivery { open, request, key: arguments.idempotency_key, fingerprint }).await
            }
        }
    }

    fn note_message(&mut self, to: &[String], subject: Option<&str>) {
        self.note.list("to", to);
        self.note.text("subject", subject.unwrap_or_default());
    }

    async fn own_draft(&self, mailbox: &Mailbox, id: Uuid) -> Result<(Uuid, Option<OriginalRequest>), ApiError> {
        draft_of(self.api, mailbox.id, id).await?;
        let raw = raw_of(self.api, mailbox.id, id).await?.unwrap_or_default();
        let message = MimeMessage::parse(&raw);
        let state = DraftState::of(message.headers(), message.limits());
        if state.agent_id != Some(ids::compact(self.caller.connection.id)) {
            let problem = "Only a draft this connection wrote itself can be replaced, and only until the owner \
                           changes it. Save a new one.";
            return Err(ApiError::invalid("draft_id", problem));
        }

        let waiting = self.api.storage.mail.waiting_approvals(mailbox.id).await?;
        if waiting.iter().any(|approval| approval.draft_id == id) {
            return Err(ApiError::invalid("draft_id", "This message waits for the owner's approval already."));
        }

        Ok((id, OriginalRequest::of_draft(&state)))
    }

    async fn save(&mut self, mailbox: &Mailbox, previous_id: Option<Uuid>, request: ComposeRequest) -> ToolAnswer {
        let SavedDraft { message, .. } = self.save_as_draft(mailbox, previous_id, request).await?;
        self.note.text("result", "draft_saved");
        told(&WrittenAnswer {
            status: "draft_saved",
            message_id: None,
            draft_id: Some(ids::compact(message.id)),
            thread_id: Some(ids::compact(message.thread_id)),
            note: DRAFT_SAVED,
        })
    }

    async fn save_as_draft(
        &self,
        mailbox: &Mailbox,
        previous_id: Option<Uuid>,
        mut request: ComposeRequest,
    ) -> Result<SavedDraft, ApiError> {
        request.written_by_agent = Some(self.caller.connection.id);
        let _reservation = reserve_for(self.api, &request)?;
        save_draft(self.api, mailbox, previous_id, request).await
    }

    async fn deliver(&mut self, delivery: Delivery) -> ToolAnswer {
        let is_empty = |text: &Option<String>| text.as_deref().is_none_or(|text| text.trim().is_empty());
        if is_empty(&delivery.request.text) && is_empty(&delivery.request.html) {
            return Err(ApiError::invalid("text", "Write the message."));
        }

        let key = usable_key(delivery.key.as_deref())?;
        let delivery = Delivery { key, ..delivery };
        match self.caller.connection.send_mode {
            AgentSendMode::Never => self.caller.check_sending().map(|()| Vec::new()),
            AgentSendMode::WithApproval => self.ask_for_approval(delivery).await,
            AgentSendMode::Direct => self.send_now(delivery).await,
        }
    }

    async fn send_now(&mut self, delivery: Delivery) -> ToolAnswer {
        let Delivery { open: OpenMailbox { person, mailbox, .. }, request, key, fingerprint } = delivery;
        let connection_id = ids::compact(self.caller.connection.id);
        let key =
            key.map(|key| format!("{MAILBOX_KEY_PREFIX}{}:agent:{connection_id}:{key}", ids::compact(mailbox.id)));
        if let Some(key) = &key
            && let Some(used) = self.api.storage.queue.used_idempotency_key(person.tenant.id, key).await?
        {
            return self.sent_before(mailbox.id, used.message_id, used.fingerprint, &fingerprint).await;
        }

        let _reservation = reserve_for(self.api, &request)?;
        let composed = compose(self.api, &mailbox, request, Purpose::Sending).await?;
        self.check_recipients(&mailbox, &composed.recipients).await?;
        let mailbox_id = mailbox.id;
        let counted_at = self.count_message().await?;
        let mail = OutgoingMail {
            tenant: person.tenant,
            mailbox,
            recipients: composed.recipients,
            message: composed.content,
            draft_id: None,
            original: composed.original,
            received_header: Vec::new(),
            remote_address: self.remote_address.clone(),
            authenticated: Some(person.user_name),
            idempotency: key.map(|key| IdempotencyKey { key, fingerprint: Some(fingerprint.clone()), lifetime: None }),
        };
        match self.api.mailbox_sender.send(mail).await {
            Ok(MailSent::Queued(copy)) => self.sent(Some(&copy), SENT),
            Ok(MailSent::AlreadyQueued { outbound_message_id, fingerprint: earlier }) => {
                self.take_back(counted_at).await;
                self.sent_before(mailbox_id, outbound_message_id, earlier, &fingerprint).await
            }
            Err(MailSendError::Refused(refusal)) => {
                self.take_back(counted_at).await;
                Err(refused(refusal, self.api.clock.now()))
            }
            Err(MailSendError::Failed(error)) => Err(error.into()),
        }
    }

    async fn sent_before(
        &mut self,
        mailbox_id: Uuid,
        outbound_message_id: Uuid,
        earlier: Option<String>,
        fingerprint: &str,
    ) -> ToolAnswer {
        if earlier.is_some_and(|earlier| earlier != fingerprint) {
            return Err(key_of_another_message());
        }

        let copy = self.api.storage.mail.sent_message(mailbox_id, outbound_message_id).await?;
        self.sent(copy.as_ref(), SENT_BEFORE)
    }

    fn sent(&mut self, copy: Option<&MailMessage>, note: &'static str) -> ToolAnswer {
        self.note.text("result", "sent");
        told(&WrittenAnswer {
            status: "sent",
            message_id: copy.map(|copy| ids::compact(copy.id)),
            draft_id: None,
            thread_id: copy.map(|copy| ids::compact(copy.thread_id)),
            note,
        })
    }

    async fn ask_for_approval(&mut self, delivery: Delivery) -> ToolAnswer {
        let Delivery { open: OpenMailbox { mailbox, .. }, request, key, fingerprint } = delivery;
        let store = &self.api.storage.mail;
        let id = match &key {
            Some(key) => approval_id_of(self.caller.connection.id, key),
            None => ids::new_id_at(self.api.clock.now()),
        };
        if key.is_some()
            && let Some(approval) = store.approval(mailbox.id, id).await?
        {
            return self.asked_before(&approval, &fingerprint);
        }

        let composed = compose(self.api, &mailbox, request.clone(), Purpose::Sending).await?;
        self.check_recipients(&mailbox, &composed.recipients).await?;
        let counted_at = self.count_message().await?;
        let saved = match self.save_as_draft(&mailbox, None, request).await {
            Ok(saved) => saved,
            Err(error) => {
                self.take_back(counted_at).await;
                return Err(error);
            }
        };
        let approval = MailApproval {
            mailbox_id: mailbox.id,
            id,
            draft_id: saved.message.id,
            agent_connection_id: self.caller.connection.id,
            fingerprint,
            state: MailApprovalState::Waiting,
            requested_at: counted_at,
            decided_by_user_id: None,
            decided_at: None,
        };
        if let Err(error) = store.add_approval(approval.clone()).await {
            store.delete(mailbox.id, &[saved.message.id], self.api.clock.now()).await?;
            self.take_back(counted_at).await;
            let earlier = match error.kind() {
                StorageErrorKind::Conflict(_) => store.approval(mailbox.id, id).await?,
                _ => None,
            };
            return match earlier {
                Some(earlier) => self.asked_before(&earlier, &approval.fingerprint),
                None => Err(error.into()),
            };
        }

        self.tell_platform(&mailbox, &approval, &saved.message).await;
        self.waits_for_approval(Some(&saved.message))
    }

    async fn tell_platform(&self, mailbox: &Mailbox, approval: &MailApproval, draft: &MailMessage) {
        if !self.api.platform_events.is_enabled() {
            return;
        }

        let connection = &self.caller.connection;
        let owner = self.api.storage.config.dashboard_user(connection.user_id).await.ok().flatten();
        let requested = RequestedApproval {
            approval_id: approval.id,
            draft_id: draft.id,
            user: NotifiedUser { id: connection.user_id, external_id: owner.and_then(|owner| owner.external_id) },
            connection_name: &connection.name,
            subject: draft.subject.as_deref().unwrap_or_default(),
        };
        let event = |tenant: &Tenant, at| events::mailbox_approval_requested(tenant, mailbox, &requested, at);
        self.api.platform_events.raise(mailbox.tenant_id, event).await;
    }

    fn asked_before(&mut self, approval: &MailApproval, fingerprint: &str) -> ToolAnswer {
        if approval.fingerprint != fingerprint {
            return Err(key_of_another_message());
        }

        match approval.state {
            MailApprovalState::Waiting => self.waits_for_approval(None),
            MailApprovalState::Approved => self.sent(None, SENT_BEFORE),
            MailApprovalState::Rejected => {
                self.note.text("result", "declined");
                told(&WrittenAnswer {
                    status: "declined",
                    message_id: None,
                    draft_id: None,
                    thread_id: None,
                    note: DECLINED,
                })
            }
        }
    }

    fn waits_for_approval(&mut self, draft: Option<&MailMessage>) -> ToolAnswer {
        self.note.text("result", "waiting_for_approval");
        told(&WrittenAnswer {
            status: "waiting_for_approval",
            message_id: None,
            draft_id: draft.map(|draft| ids::compact(draft.id)),
            thread_id: draft.map(|draft| ids::compact(draft.thread_id)),
            note: WAITING,
        })
    }

    async fn check_recipients(&self, mailbox: &Mailbox, recipients: &[EmailAddress]) -> Result<(), ApiError> {
        let connection = &self.caller.connection;
        let own = OwnAddresses::of(&self.api.storage.config, mailbox.id).await?;
        let others = recipients.iter().map(EmailAddress::as_str).filter(|address| !own.contains(address));
        let (refused, rule): (Vec<String>, _) = match connection.recipient_rule {
            AgentRecipientRule::Anyone => return Ok(()),
            AgentRecipientRule::KnownContacts => {
                let others: Vec<_> = others.map(str::to_owned).collect();
                let unknown = self.api.storage.mail.unknown_contacts(mailbox.id, &others).await?;
                (unknown, "people the owner has written to before")
            }
            AgentRecipientRule::List => {
                let is_listed = |address: &&str| is_on_list(address, &connection.recipients);
                let refused = others.filter(|address| !is_listed(address)).map(str::to_owned).collect();
                (refused, "the addresses the owner listed for it")
            }
        };
        if refused.is_empty() {
            return Ok(());
        }

        let detail = format!(
            "This connection may write only to {rule}, not to {}. Nothing was sent. The owner can change that in the \
             settings of the webmail.",
            refused.join(", ")
        );
        Err(ApiError::forbidden(detail).reason("recipient_not_allowed"))
    }

    async fn count_message(&self) -> Result<OffsetDateTime, ApiError> {
        let now = self.api.clock.now();
        if self.api.storage.config.try_count_agent_send(self.caller.connection.id, now).await? {
            return Ok(now);
        }

        let detail = "This connection has sent as many messages as the owner allows in one day.";
        Err(ApiError::rate_limited(detail, until_next_day(now)).reason("daily_limit"))
    }

    async fn take_back(&self, counted_at: OffsetDateTime) {
        let id = self.caller.connection.id;
        if let Err(error) = self.api.storage.config.take_back_agent_send(id, counted_at).await {
            let message = "a message that was not sent still counts for the daily limit of an AI connection";
            self.api.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }
}

fn reserve_for<'a>(api: &'a Api, request: &ComposeRequest) -> Result<Option<Reservation<'a>>, ApiError> {
    let reserve = || api.send_budget.reserve(api.settings().smtp.max_message_size);
    request.has_attachments().then(reserve).transpose()
}

struct ReplyRecipients {
    from: Option<String>,
    to: Vec<String>,
    cc: Vec<String>,
}

impl ReplyRecipients {
    fn of(message: &MailMessage, own: &OwnAddresses, reply_all: bool) -> Self {
        let addresses = addresses_of(message);
        let is_own = |entry: &AddressEntry| own.contains(&entry.address);
        let from = message.from_address.as_deref();
        let is_from_self = from.is_some_and(|from| own.contains(from));
        let answered: Vec<AddressEntry> = if is_from_self {
            addresses.to.clone()
        } else if !addresses.reply_to.is_empty() {
            addresses.reply_to.clone()
        } else {
            let sender = |address: &str| AddressEntry { name: message.from_name.clone(), address: address.to_owned() };
            from.map(sender).into_iter().collect()
        };
        let mut chosen: Vec<String> = Vec::new();
        let mut take = |entries: Vec<AddressEntry>| -> Vec<String> {
            let mut taken = Vec::new();
            for entry in entries {
                let address = comparable(&entry.address);
                if !is_own(&entry) && !chosen.contains(&address) {
                    chosen.push(address);
                    taken.push(written_address(&entry));
                }
            }

            taken
        };
        let to = take(answered);
        let cc = if reply_all { take([addresses.to.clone(), addresses.cc.clone()].concat()) } else { Vec::new() };
        let written_to = || addresses.to.iter().chain(&addresses.cc).find_map(|entry| own.find(&entry.address));
        let own_address = from.and_then(|from| own.find(from)).or_else(written_to);
        Self { from: own_address.map(str::to_owned), to, cc }
    }
}

fn reply_subject(subject: &str) -> String {
    let is_reply = subject.get(..3).is_some_and(|start| start.eq_ignore_ascii_case("re:"));
    if is_reply { subject.to_owned() } else { format!("{REPLY_MARK}{subject}").trim_end().to_owned() }
}

fn is_on_list(address: &str, list: &[String]) -> bool {
    let address = comparable(address);
    let domain = address.rsplit_once('@').map_or("", |(_, domain)| domain);
    list.iter().any(|entry| match entry.strip_prefix('@') {
        Some(listed) => listed == domain,
        None => *entry == address,
    })
}

fn key_of_another_message() -> ApiError {
    ApiError::new(ErrorCode::IdempotencyConflict, KEY_OF_ANOTHER_MESSAGE)
}

fn usable_key(key: Option<&str>) -> Result<Option<String>, ApiError> {
    let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) else {
        return Ok(None);
    };
    if is_longer_than(key, LONGEST_KEY) {
        return Err(ApiError::invalid("idempotency_key", format!("At most {LONGEST_KEY} characters.")));
    }

    Ok(Some(hex::encode(digest(&SHA256, key.as_bytes()).as_ref())))
}

fn approval_id_of(connection_id: Uuid, key: &str) -> Uuid {
    let digest = digest(&SHA256, format!("{connection_id}\n{key}").as_bytes());
    let bytes = digest.as_ref().first_chunk().expect("a SHA-256 digest is longer than an id");
    uuid::Builder::from_custom_bytes(*bytes).into_uuid()
}

fn chosen(files: Vec<FileToAttach>) -> Result<Vec<ChosenAttachment>, ApiError> {
    files.into_iter().enumerate().map(|(index, file)| chosen_file(index, file)).collect()
}

fn chosen_file(index: usize, file: FileToAttach) -> Result<ChosenAttachment, ApiError> {
    let refuse =
        |member: &str, problem: String| Err(ApiError::invalid(format!("attachments[{index}].{member}"), problem));
    match file {
        FileToAttach {
            message_id: Some(id), section: Some(section), file_name: None, content_base64: None, ..
        } => {
            let Some(id) = parse_id(id.trim()) else {
                return refuse("message_id", "Give the id exactly as an earlier answer had it.".to_owned());
            };
            Ok(ChosenAttachment { message_id: Some(Id(id)), section: Some(section), ..ChosenAttachment::default() })
        }
        FileToAttach {
            message_id: None,
            section: None,
            file_name: Some(name),
            content_base64: Some(content),
            content_type,
        } => {
            if name.trim().is_empty() || is_longer_than(&name, MAX_FILE_NAME_CHARS) {
                return refuse("file_name", format!("1 to {MAX_FILE_NAME_CHARS} characters."));
            }

            let encoded: String = content.split_ascii_whitespace().collect();
            let Ok(content) = STANDARD.decode(encoded) else {
                return refuse("content_base64", "Not valid base64.".to_owned());
            };
            let content_type = content_type.unwrap_or_default().trim().to_ascii_lowercase();
            let new_file = NewFile { name, content_type, content: Bytes::from(content) };
            Ok(ChosenAttachment { new_file: Some(new_file), ..ChosenAttachment::default() })
        }
        _ => refuse("file_name", "Give either message_id and section, or file_name and content_base64.".to_owned()),
    }
}
