use std::collections::HashMap;

use eggmail_core::{ids, timestamps};
use eggmail_mime::AddressEntry;
use eggmail_storage::records::{MailboxMembership, MailboxPermission, MailboxSignature};
use serde::{Deserialize, Serialize};

use crate::api::Api;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::text::is_longer_than;
use crate::mailboxes::own_addresses::OwnAddresses;

const MAX_SIGNATURE_CHARS: usize = 50_000;
const MAX_CONTACT_PART_CHARS: usize = 200;
const DEFAULT_CONTACTS: usize = 10;
const MAX_CONTACTS: usize = 50;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OwnMailboxAnswer {
    id: String,
    address: String,
    display_name: String,
    aliases: Vec<String>,
    permission: &'static str,
    is_shared: bool,
    status: &'static str,
    quota_bytes: i64,
    used_bytes: i64,
    message_count: i64,
    unseen_count: i64,
    change_sequence: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MemberAnswer {
    user_name: String,
    permission: &'static str,
    added_at: String,
    is_me: bool,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct SignatureAnswer {
    html: String,
    on_new_mail: bool,
    on_replies: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SignatureRequest {
    html: Option<String>,
    on_new_mail: Option<bool>,
    on_replies: Option<bool>,
}

pub async fn list(call: Call) -> Answer {
    let person = call.person().await?;
    let memberships = call.api.storage.config.mailboxes_of_user(person.user_id).await?;
    let is_own = |membership: &MailboxMembership| membership.mailbox.tenant_id == person.tenant.id;
    let memberships: Vec<_> = memberships.into_iter().filter(is_own).collect();
    let items = own_mailboxes(&call.api, memberships).await?;
    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn show(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let membership = MailboxMembership { mailbox: open.mailbox, permission: open.permission };
    let mailbox = own_mailboxes(&call.api, vec![membership]).await?.pop();
    answers::ok(&mailbox.ok_or_else(|| ApiError::not_found("Mailbox not found."))?)
}

async fn own_mailboxes(api: &Api, memberships: Vec<MailboxMembership>) -> Result<Vec<OwnMailboxAnswer>, ApiError> {
    let ids: Vec<_> = memberships.iter().map(|membership| membership.mailbox.id).collect();
    let store = &api.storage.mail;
    let usage: HashMap<_, _> = store.usage(&ids).await?.into_iter().map(|usage| (usage.mailbox_id, usage)).collect();
    let unseen: HashMap<_, _> = store.unseen_in_inboxes(&ids).await?.into_iter().collect();
    let mut answers = Vec::with_capacity(memberships.len());
    for MailboxMembership { mailbox, permission } in memberships {
        let own = OwnAddresses::of(&api.storage.config, mailbox.id).await?;
        let is_shared = api.storage.config.mailbox_members(mailbox.id).await?.len() > 1;
        let usage = usage.get(&mailbox.id);
        answers.push(OwnMailboxAnswer {
            id: ids::compact(mailbox.id),
            quota_bytes: api.quotas.of(&mailbox),
            aliases: own.aliases().map(str::to_owned).collect(),
            permission: permission.name(),
            is_shared,
            status: mailbox.status.name(),
            used_bytes: usage.map_or(0, |usage| usage.used_bytes),
            message_count: usage.map_or(0, |usage| usage.message_count),
            unseen_count: unseen.get(&mailbox.id).copied().unwrap_or_default(),
            change_sequence: usage.map_or(0, |usage| usage.change_sequence),
            address: mailbox.address,
            display_name: mailbox.display_name,
        });
    }

    Ok(answers)
}

pub async fn members(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let config = &call.api.storage.config;
    let members = config.mailbox_members(open.mailbox.id).await?;
    let mut items = Vec::with_capacity(members.len());
    for member in members {
        let Some(user) = config.dashboard_user(member.user_id).await? else {
            continue;
        };
        items.push(MemberAnswer {
            user_name: user.user_name,
            permission: member.permission.name(),
            added_at: timestamps::iso_milliseconds(member.created_at),
            is_me: member.user_id == open.person.user_id,
        });
    }

    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn signature(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let signature = call.api.storage.config.mailbox_signature(open.mailbox.id).await?;
    answers::ok(&signature.map(signature_answer).unwrap_or_default())
}

pub async fn set_signature(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Manage).await?;
    let request = call.read::<SignatureRequest>().await?;
    let html = request.html.ok_or_else(|| ApiError::invalid("html", "The signature is required; it may be empty."))?;
    if is_longer_than(&html, MAX_SIGNATURE_CHARS) || html.contains('\0') {
        return Err(ApiError::invalid("html", format!("At most {MAX_SIGNATURE_CHARS} characters, without NUL.")));
    }

    let signature = MailboxSignature {
        mailbox_id: open.mailbox.id,
        html,
        on_new_mail: request.on_new_mail.unwrap_or(true),
        on_replies: request.on_replies.unwrap_or(true),
        changed_at: call.api.clock.now(),
    };
    call.api.storage.config.set_mailbox_signature(&signature).await?;
    answers::ok(&signature_answer(signature))
}

fn signature_answer(signature: MailboxSignature) -> SignatureAnswer {
    SignatureAnswer {
        html: signature.html,
        on_new_mail: signature.on_new_mail,
        on_replies: signature.on_replies,
    }
}

pub async fn contacts(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let mut query = call.query();
    let part = query.text("q", MAX_CONTACT_PART_CHARS).unwrap_or_default();
    let limit = query.number("limit", DEFAULT_CONTACTS, 1, MAX_CONTACTS);
    query.check()?;
    let contacts = call.api.storage.mail.find_contacts(open.mailbox.id, part.trim(), limit).await?;
    let items = contacts.into_iter().map(|contact| AddressEntry { name: contact.name, address: contact.address });
    answers::ok(&Listing { items: items.collect(), next_cursor: None })
}
