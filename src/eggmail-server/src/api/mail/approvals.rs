use std::collections::{BTreeSet, HashMap};

use eggmail_core::log::LogLevel;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{
    IdempotencyKey, MailApproval, MailApprovalState, MailFlags, MailMessage, MailboxPermission,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::{OpenMailbox, folders_of};
use super::compose::{ComposeRequest, Purpose, compose};
use super::messages::raw_of;
use super::sending::{queued, refused};
use super::summaries::MessageSummary;
use crate::api::answers::{self, Answer, Listing};
use crate::api::background::run_where_it_fits;
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::json::Id;
use crate::api::sending::MAILBOX_KEY_PREFIX;
use crate::api::{Api, LOG_SOURCE};
use crate::mailboxes::sending::{MailSendError, MailSent, OutgoingMail};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ApprovalAnswer {
    id: String,
    draft_id: String,
    requested_at: String,
    connection: Option<ConnectionAnswer>,
    draft: MessageSummary,
}

#[derive(Clone, Serialize)]
struct ConnectionAnswer {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SendRequest {
    draft_id: Id,
}

pub async fn list(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let (api, now) = (&call.api, call.api.clock.now());
    let approvals = api.storage.mail.waiting_approvals(open.mailbox.id).await?;
    let draft_ids: Vec<_> = approvals.iter().map(|approval| approval.draft_id).collect();
    let drafts = drafts_of(api, &open, &draft_ids).await?;
    let drafts: HashMap<_, _> = drafts.into_iter().map(|draft| (draft.id, draft)).collect();
    let asking: BTreeSet<_> = approvals.iter().map(|approval| approval.agent_connection_id).collect();
    let mut connections = HashMap::new();
    for id in asking {
        if let Some(connection) = api.storage.config.agent_connection(id).await? {
            connections.insert(id, ConnectionAnswer { id: ids::compact(id), name: connection.name });
        }
    }

    let answer_of = |approval: &MailApproval| {
        Some(ApprovalAnswer {
            draft: MessageSummary::of(drafts.get(&approval.draft_id)?, now),
            id: ids::compact(approval.id),
            draft_id: ids::compact(approval.draft_id),
            requested_at: timestamps::iso_milliseconds(approval.requested_at),
            connection: connections.get(&approval.agent_connection_id).cloned(),
        })
    };
    let items: Vec<_> = approvals.iter().filter_map(answer_of).collect();
    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn send(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let SendRequest { draft_id: Id(draft_id) } = call.read().await?;
    let approval = waiting(&call, &open).await?;
    let is_there = !drafts_of(&call.api, &open, &[approval.draft_id]).await?.is_empty();
    if approval.draft_id != draft_id || !is_there {
        let detail = "The message was changed or deleted meanwhile. Look at it again.";
        return Err(ApiError::conflict(detail).reason("draft_changed"));
    }

    let api = &call.api;
    let raw = raw_of(api, open.mailbox.id, draft_id).await?.ok_or_else(unknown_approval)?;
    let _reservation = api.send_budget.reserve(api.settings().smtp.max_message_size)?;
    let request = run_where_it_fits(raw.len(), move || Ok(ComposeRequest::of_draft(draft_id, &raw))).await?;
    let composed = compose(api, &open.mailbox, request, Purpose::Sending).await?;
    decide(api, &open, approval.id, MailApprovalState::Approved).await?;
    let mailbox_id = open.mailbox.id;
    let key = format!("{MAILBOX_KEY_PREFIX}{}:approval:{}", ids::compact(mailbox_id), ids::compact(approval.id));
    let mail = OutgoingMail {
        tenant: open.person.tenant,
        mailbox: open.mailbox,
        recipients: composed.recipients,
        message: composed.content,
        draft_id: Some(draft_id),
        original: composed.original,
        received_header: Vec::new(),
        remote_address: Some(call.client.address.to_string()),
        authenticated: Some(open.person.user_name),
        idempotency: Some(IdempotencyKey { key, fingerprint: None, lifetime: None }),
    };
    let error = match api.mailbox_sender.send(mail).await {
        Ok(MailSent::Queued(copy)) => return queued(Some(&copy)),
        Ok(MailSent::AlreadyQueued { outbound_message_id, .. }) => {
            return queued(api.storage.mail.sent_message(mailbox_id, outbound_message_id).await?.as_ref());
        }
        Err(MailSendError::Refused(refusal)) => refused(refusal, api.clock.now()),
        Err(MailSendError::Failed(error)) => error.into(),
    };
    if let Err(problem) = api.storage.mail.reopen_approval(mailbox_id, approval.id).await {
        let message = "a message that could not be sent no longer waits for approval; it is still among the drafts";
        api.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&problem));
    }

    Err(error)
}

pub async fn discard(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let approval = waiting(&call, &open).await?;
    decide(&call.api, &open, approval.id, MailApprovalState::Rejected).await?;
    let store = &call.api.storage.mail;
    store.delete(open.mailbox.id, &[approval.draft_id], call.api.clock.now()).await?;
    answers::no_content()
}

async fn waiting(call: &Call, open: &OpenMailbox) -> Result<MailApproval, ApiError> {
    let id = call.path_id("approvalId").ok_or_else(unknown_approval)?;
    let approval = call.api.storage.mail.approval(open.mailbox.id, id).await?.ok_or_else(unknown_approval)?;
    if approval.state == MailApprovalState::Waiting { Ok(approval) } else { Err(decided_before()) }
}

async fn decide(api: &Api, open: &OpenMailbox, id: Uuid, state: MailApprovalState) -> Result<(), ApiError> {
    let (store, now) = (&api.storage.mail, api.clock.now());
    let decided = store.decide_approval(open.mailbox.id, id, state, open.person.user_id, now).await?;
    decided.map(|_| ()).ok_or_else(decided_before)
}

async fn drafts_of(api: &Api, open: &OpenMailbox, ids: &[Uuid]) -> Result<Vec<MailMessage>, ApiError> {
    let folders = folders_of(api, &open.mailbox).await?;
    let is_discarded = |message: &MailMessage| {
        folders.iter().any(|folder| folder.id == message.folder_id && folder.role.discards_mail())
    };
    let mut drafts = api.storage.mail.messages(open.mailbox.id, ids).await?;
    drafts.retain(|message| message.flags.contains(MailFlags::DRAFT) && !is_discarded(message));
    Ok(drafts)
}

fn unknown_approval() -> ApiError {
    ApiError::not_found("Message waiting for approval not found.")
}

fn decided_before() -> ApiError {
    ApiError::conflict("Somebody already decided about this message.").reason("already_decided")
}
