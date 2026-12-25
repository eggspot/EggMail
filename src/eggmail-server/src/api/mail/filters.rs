use eggmail_storage::records::{InboundMessage, MailboxPermission, MailboxPreference};
use serde::Deserialize;
use uuid::Uuid;

use super::access::OpenMailbox;
use super::rules::note_mailbox;
use crate::api::answers::{self, Answer, Listing};
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::protection::{
    HeldAnswer, discard, find_held, forget_sender, held_in, held_page, release, save_sender, senders_of,
};
use crate::api::text::{has_unsafe_character, is_longer_than};
use crate::company_policy::CompanyPolicy;
use crate::mail_rules::actions::problem_of_addresses;
use crate::mailboxes::own_addresses::OwnAddresses;
use crate::mailboxes::preferences::{AutoReply, Forwarding, allowed_targets, checked_time};
use crate::protection::quarantine::{HeldFor, HeldNote};

const LONGEST_SUBJECT: usize = 200;
const LONGEST_REPLY: usize = 10_000;
const HELD_OF_ONE_GROUP: usize = 100;

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct AutoReplyRequest {
    is_on: bool,
    starts_at: Option<String>,
    ends_at: Option<String>,
    subject: String,
    text: String,
    only_company: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
struct ForwardingRequest {
    addresses: Vec<String>,
    keeps_copy: bool,
}

pub async fn auto_reply(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    answers::ok(&AutoReply::of(preference_of(&call, &open).await?.as_ref()))
}

pub async fn set_auto_reply(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Manage).await?;
    let request: AutoReplyRequest = call.read().await?;
    let mut errors = FieldErrors::default();
    let mut time_of = |text: Option<String>, field: &'static str| {
        let text = text.filter(|text| !text.is_empty())?;
        let time = checked_time(&text);
        if time.is_none() {
            errors.add(field, "Write a time like 2027-01-31T08:00:00Z.");
        }

        time
    };
    let (starts_at, ends_at) = (time_of(request.starts_at, "startsAt"), time_of(request.ends_at, "endsAt"));
    if starts_at.as_ref().zip(ends_at.as_ref()).is_some_and(|(starts_at, ends_at)| ends_at <= starts_at) {
        errors.add("endsAt", "Must be after the start.");
    }

    if is_longer_than(&request.subject, LONGEST_SUBJECT) || has_unsafe_character(&request.subject) {
        errors.add("subject", format!("At most {LONGEST_SUBJECT} characters on one line."));
    }

    if is_longer_than(&request.text, LONGEST_REPLY) || request.text.contains('\0') {
        errors.add("text", format!("At most {LONGEST_REPLY} characters."));
    } else if request.is_on && request.text.trim().is_empty() {
        errors.add("text", "Write the text people get.");
    }

    errors.check()?;
    let reply = AutoReply {
        is_on: request.is_on,
        starts_at,
        ends_at,
        subject: request.subject.trim().to_owned(),
        text: request.text,
        only_company: request.only_company,
    };
    let store = &call.api.storage.mail;
    let current = preference_of(&call, &open).await?;
    let is_new_text = AutoReply::of(current.as_ref()) != reply;
    let json = serde_json::to_string(&reply).map_err(ApiError::failed)?;
    let preference = MailboxPreference { auto_reply_json: Some(json), ..changed(&call, &open, current) };
    store.set_preference(&preference).await?;
    if is_new_text {
        store.forget_auto_replies(open.mailbox.id).await?;
    }

    note_mailbox(&call, &open);
    call.note_detail("isOn", reply.is_on);
    answers::ok(&reply)
}

pub async fn forwarding(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    answers::ok(&Forwarding::of(preference_of(&call, &open).await?.as_ref()))
}

pub async fn set_forwarding(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Manage).await?;
    let request: ForwardingRequest = call.read().await?;
    let mut addresses: Vec<String> = Vec::new();
    for address in request.addresses.iter().map(|address| address.trim().to_lowercase()) {
        if !address.is_empty() && !addresses.contains(&address) {
            addresses.push(address);
        }
    }

    if !addresses.is_empty() {
        if let Some(problem) = problem_of_addresses(&addresses) {
            return Err(ApiError::invalid("addresses", problem));
        }

        check_targets(&call, &open, &addresses).await?;
    }

    let forwarding = Forwarding { keeps_copy: request.keeps_copy || addresses.is_empty(), addresses };
    let current = preference_of(&call, &open).await?;
    let json = serde_json::to_string(&forwarding).map_err(ApiError::failed)?;
    let preference = MailboxPreference { forward_json: Some(json), ..changed(&call, &open, current) };
    call.api.storage.mail.set_preference(&preference).await?;
    note_mailbox(&call, &open);
    call.note_detail("addresses", forwarding.addresses.clone());
    answers::ok(&forwarding)
}

pub async fn check_targets(call: &Call, open: &OpenMailbox, addresses: &[String]) -> Result<(), ApiError> {
    let own = OwnAddresses::of(&call.api.storage.config, open.mailbox.id).await?;
    if addresses.iter().any(|address| own.contains(address)) {
        return Err(ApiError::invalid("addresses", "Mail cannot be forwarded to the mailbox itself."));
    }

    let rules = call.api.deliveries.protection().rules_of(open.mailbox.tenant_id).await?;
    let distinct = allowed_targets(&rules, addresses.iter().cloned());
    if addresses.iter().any(|address| !distinct.contains(&address.to_lowercase())) {
        let detail = "Your company does not let mail be forwarded to this address.";
        return Err(ApiError::forbidden(detail).reason("forwarding_not_allowed"));
    }

    Ok(())
}

async fn preference_of(call: &Call, open: &OpenMailbox) -> Result<Option<MailboxPreference>, ApiError> {
    Ok(call.api.storage.mail.preference(open.mailbox.id).await?)
}

fn changed(call: &Call, open: &OpenMailbox, current: Option<MailboxPreference>) -> MailboxPreference {
    let (auto_reply_json, forward_json) =
        current.map(|current| (current.auto_reply_json, current.forward_json)).unwrap_or_default();
    MailboxPreference { mailbox_id: open.mailbox.id, auto_reply_json, forward_json, changed_at: call.api.clock.now() }
}

pub async fn senders(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    senders_of(&call.api, open.mailbox.tenant_id, Some(open.mailbox.id)).await
}

pub async fn add_sender(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    save_sender(&call, open.mailbox.tenant_id, Some(open.mailbox.id)).await
}

pub async fn remove_sender(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    forget_sender(&call, open.mailbox.tenant_id, Some(open.mailbox.id), "senderId").await
}

pub async fn quarantine(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    held_in(&call, open.mailbox.tenant_id, Some(open.mailbox.id)).await
}

pub async fn release_held(call: Call) -> Answer {
    let (message, note) = held_for_mailbox(&call).await?;
    release(&call, &message, &note).await
}

pub async fn discard_held(call: Call) -> Answer {
    let (message, note) = held_for_mailbox(&call).await?;
    discard(&call, &message, &note).await
}

async fn held_for_mailbox(call: &Call) -> Result<(InboundMessage, HeldNote), ApiError> {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let (message, note) = find_held(call, open.mailbox.tenant_id, "messageId").await?;
    if note.held_for != HeldFor::Mailbox || message.route_id != Some(open.mailbox.id) {
        return Err(ApiError::not_found("This message is not in quarantine."));
    }

    if note.because.is_harmful() || !CompanyPolicy::of(&open.person.tenant).people_release_mail {
        let detail = "Only an administrator of your company can decide about this message.";
        return Err(ApiError::forbidden(detail).reason("administrator_decides"));
    }

    Ok((message, note))
}

pub async fn waiting_for_groups(call: Call) -> Answer {
    let person = call.person().await?;
    let mut items: Vec<HeldAnswer> = Vec::new();
    for group_id in moderated_by(&call, &person).await? {
        let page = held_page(&call.api, person.tenant.id, Some(group_id), HELD_OF_ONE_GROUP, None, None).await?;
        items.extend(page.items);
    }

    items.sort_by(|one, other| other.received_at().cmp(one.received_at()));
    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn approve_for_group(call: Call) -> Answer {
    let (message, note) = held_for_group(&call).await?;
    release(&call, &message, &note).await
}

pub async fn refuse_for_group(call: Call) -> Answer {
    let (message, note) = held_for_group(&call).await?;
    discard(&call, &message, &note).await
}

async fn held_for_group(call: &Call) -> Result<(InboundMessage, HeldNote), ApiError> {
    let person = call.person().await?;
    let (message, note) = find_held(call, person.tenant.id, "messageId").await?;
    let is_theirs = match message.route_id {
        Some(group_id) => note.held_for == HeldFor::Group && moderated_by(call, &person).await?.contains(&group_id),
        None => false,
    };
    if !is_theirs || note.because.is_harmful() {
        return Err(ApiError::not_found("No message of a group you look after waits under this id."));
    }

    Ok((message, note))
}

async fn moderated_by(call: &Call, person: &Person) -> Result<Vec<Uuid>, ApiError> {
    let config = &call.api.storage.config;
    let groups = config.members_of_mail_groups(person.tenant.id).await?;
    let moderated: Vec<_> =
        groups.into_iter().filter(|(_, members)| members.iter().any(|member| member.is_moderator)).collect();
    if moderated.is_empty() {
        return Ok(Vec::new());
    }

    let mut own = Vec::new();
    for membership in config.mailboxes_of_user(person.user_id).await? {
        if membership.permission.includes(MailboxPermission::Send) {
            own.push(OwnAddresses::of(config, membership.mailbox.id).await?);
        }
    }

    let is_me = |address: &str| own.iter().any(|addresses| addresses.contains(address));
    let looks_after = moderated
        .into_iter()
        .filter(|(_, members)| members.iter().any(|member| member.is_moderator && is_me(&member.address)));
    Ok(looks_after.map(|(id, _)| id).collect())
}
