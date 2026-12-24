use std::cmp::Reverse;
use std::collections::HashSet;

use eggmail_core::email_address::normalize_domain;
use eggmail_core::{EmailAddress, ids, timestamps};
use eggmail_storage::records::{AgentActivity, AgentConnection, AgentRecipientRule, AgentSendMode, OAuthClient};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use url::Url;
use uuid::Uuid;

use crate::api::agents::oauth::clients::document_url;
use crate::api::answers::{self, Answer, Listing, optional_id, optional_time};
use crate::api::authentication::Person;
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::json::Id;
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH};
use crate::mailboxes::own_addresses::comparable;
use crate::security::api_keys::{self, KeyKind};

const MAX_PER_PERSON: usize = 50;
const MAX_MAILBOXES: usize = 50;
const MAX_ALLOWED_RECIPIENTS: usize = 100;
const LONGEST_NAME: usize = 100;
const MESSAGES_A_DAY: i64 = 20;
const MOST_MESSAGES_A_DAY: i64 = 1000;
const SHOWN_ACTIVITIES: usize = 50;
const MAX_ACTIVITIES: usize = 200;

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GrantRequest {
    name: Option<String>,
    mailbox_ids: Option<Vec<Id>>,
    can_draft: Option<bool>,
    can_organize: Option<bool>,
    sending: Option<String>,
    recipients: Option<String>,
    allowed_recipients: Option<Vec<String>>,
    daily_send_limit: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AgentAnswer {
    id: String,
    name: String,
    mailbox_ids: Vec<String>,
    can_draft: bool,
    can_organize: bool,
    sending: &'static str,
    recipients: &'static str,
    allowed_recipients: Vec<String>,
    daily_send_limit: i64,
    sent_today: i64,
    client: Option<ClientAnswer>,
    created_at: String,
    last_used_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientAnswer {
    id: String,
    name: String,
    host: Option<String>,
    is_verified: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivityAnswer {
    id: String,
    agent_id: String,
    mailbox_id: Option<String>,
    at: String,
    action: String,
    detail: Map<String, Value>,
    refused: bool,
}

impl ClientAnswer {
    pub fn of(client: OAuthClient) -> Self {
        let document = document_url(&client.client_id);
        Self {
            host: document.as_ref().and_then(Url::host_str).map(str::to_owned),
            is_verified: document.is_some(),
            id: client.client_id,
            name: client.name,
        }
    }
}

impl AgentAnswer {
    async fn of(api: &Api, connection: AgentConnection) -> Result<Self, ApiError> {
        let client = match &connection.client_id {
            Some(client_id) => api.storage.config.oauth_client(client_id).await?,
            None => None,
        };
        Ok(Self {
            id: ids::compact(connection.id),
            sent_today: connection.sent_on(api.clock.now()),
            name: connection.name,
            mailbox_ids: connection.mailbox_ids.into_iter().map(ids::compact).collect(),
            can_draft: connection.can_draft,
            can_organize: connection.can_organize,
            sending: connection.send_mode.name(),
            recipients: connection.recipient_rule.name(),
            allowed_recipients: connection.recipients,
            daily_send_limit: connection.daily_send_limit,
            client: client.map(ClientAnswer::of),
            created_at: timestamps::iso_milliseconds(connection.created_at),
            last_used_at: optional_time(connection.last_used_at),
            key: None,
        })
    }
}

impl From<AgentActivity> for ActivityAnswer {
    fn from(activity: AgentActivity) -> Self {
        let detail = activity.detail.as_deref().and_then(|detail| serde_json::from_str(detail).ok());
        Self {
            id: ids::compact(activity.id),
            agent_id: ids::compact(activity.agent_connection_id),
            mailbox_id: optional_id(activity.mailbox_id),
            at: timestamps::iso_milliseconds(activity.at),
            action: activity.action,
            detail: detail.unwrap_or_default(),
            refused: activity.refused,
        }
    }
}

impl GrantRequest {
    pub async fn new_connection(self, api: &Api, person: &Person) -> Result<AgentConnection, ApiError> {
        if connections_of(api, person.user_id).await?.len() >= MAX_PER_PERSON {
            let detail = format!("There are {MAX_PER_PERSON} AI connections already. End one that is no longer used.");
            return Err(ApiError::conflict(detail).reason("too_many_agents"));
        }

        let mut errors = FieldErrors::default();
        if self.name.is_none() {
            errors.add("name", "Name the AI or the job it does.");
        }

        if self.mailbox_ids.is_none() {
            errors.add("mailboxIds", "Name the mailboxes it may use.");
        }

        errors.check()?;
        let mut connection = without_permissions(person.user_id, api.clock.now());
        self.apply(api, person, &mut connection).await?;
        Ok(connection)
    }

    async fn apply(self, api: &Api, person: &Person, connection: &mut AgentConnection) -> Result<(), ApiError> {
        let mut errors = FieldErrors::default();
        if let Some(name) = self.name {
            connection.name = name.trim().to_owned();
            if !is_name(&connection.name, LONGEST_NAME) {
                errors.add("name", format!("1 to {LONGEST_NAME} characters."));
            }
        }

        if let Some(mailbox_ids) = self.mailbox_ids {
            connection.mailbox_ids = own_mailboxes(api, person, mailbox_ids, &mut errors).await?;
        }

        connection.can_draft = self.can_draft.unwrap_or(connection.can_draft);
        connection.can_organize = self.can_organize.unwrap_or(connection.can_organize);
        if let Some(sending) = self.sending {
            match AgentSendMode::of_name(&sending) {
                Some(mode) => connection.send_mode = mode,
                None => errors.add("sending", format!("Must be one of: {}.", AgentSendMode::all_names())),
            }
        }

        if let Some(rule) = self.recipients {
            match AgentRecipientRule::of_name(&rule) {
                Some(rule) => connection.recipient_rule = rule,
                None => errors.add("recipients", format!("Must be one of: {}.", AgentRecipientRule::all_names())),
            }
        }

        let names_nobody = self.allowed_recipients.as_ref().map_or(connection.recipients.is_empty(), Vec::is_empty);
        if let Some(allowed) = self.allowed_recipients {
            connection.recipients = listed_recipients(&allowed, &mut errors);
        }

        if connection.recipient_rule == AgentRecipientRule::List && names_nobody {
            errors.add("allowedRecipients", "Name the addresses or domains it may write to.");
        }

        if let Some(limit) = self.daily_send_limit {
            connection.daily_send_limit = limit;
            if !(1..=MOST_MESSAGES_A_DAY).contains(&limit) {
                errors.add("dailySendLimit", format!("Must be a whole number from 1 to {MOST_MESSAGES_A_DAY}."));
            }
        }

        errors.check()
    }
}

fn without_permissions(user_id: Uuid, now: OffsetDateTime) -> AgentConnection {
    AgentConnection {
        id: ids::new_id_at(now),
        user_id,
        name: String::new(),
        mailbox_ids: Vec::new(),
        can_draft: false,
        can_organize: false,
        send_mode: AgentSendMode::Never,
        recipient_rule: AgentRecipientRule::KnownContacts,
        recipients: Vec::new(),
        daily_send_limit: MESSAGES_A_DAY,
        client_id: None,
        key_hash: None,
        refresh_token_hash: None,
        previous_refresh_token_hash: None,
        refresh_token_rotated_at: None,
        refresh_secret: None,
        send_day: 0,
        send_count: 0,
        created_at: now,
        last_used_at: None,
        revoked_at: None,
    }
}

async fn own_mailboxes(
    api: &Api,
    person: &Person,
    asked: Vec<Id>,
    errors: &mut FieldErrors,
) -> Result<Vec<Uuid>, ApiError> {
    if !(1..=MAX_MAILBOXES).contains(&asked.len()) {
        errors.add("mailboxIds", format!("Name 1 to {MAX_MAILBOXES} mailboxes."));
        return Ok(Vec::new());
    }

    let memberships = api.storage.config.mailboxes_of_user(person.user_id).await?;
    let own = memberships.iter().map(|membership| &membership.mailbox);
    let own: HashSet<_> =
        own.filter(|mailbox| mailbox.tenant_id == person.tenant.id).map(|mailbox| mailbox.id).collect();
    let mut chosen = Vec::with_capacity(asked.len());
    for (index, Id(id)) in asked.into_iter().enumerate() {
        if !own.contains(&id) {
            errors.add(format!("mailboxIds[{index}]"), "You have no such mailbox.");
        } else if !chosen.contains(&id) {
            chosen.push(id);
        }
    }

    Ok(chosen)
}

fn listed_recipients(asked: &[String], errors: &mut FieldErrors) -> Vec<String> {
    if asked.len() > MAX_ALLOWED_RECIPIENTS {
        errors.add("allowedRecipients", format!("Name at most {MAX_ALLOWED_RECIPIENTS} addresses or domains."));
        return Vec::new();
    }

    let mut listed = Vec::with_capacity(asked.len());
    for (index, text) in asked.iter().enumerate() {
        match listed_recipient(text.trim()) {
            Some(recipient) if listed.contains(&recipient) => {}
            Some(recipient) => listed.push(recipient),
            None => errors.add(
                format!("allowedRecipients[{index}]"),
                "An address such as anna@example.com, or a whole domain such as @example.com.",
            ),
        }
    }

    listed
}

fn listed_recipient(text: &str) -> Option<String> {
    if let Some(domain) = text.strip_prefix('@') {
        return normalize_domain(domain, true).map(|domain| format!("@{domain}"));
    }

    let address = EmailAddress::parse(text, true).ok().filter(|address| !address.is_null())?;
    Some(comparable(address.as_str()))
}

fn is_usable(connection: &AgentConnection) -> bool {
    connection.key_hash.is_some() || connection.refresh_token_hash.is_some()
}

async fn connections_of(api: &Api, user_id: Uuid) -> Result<Vec<AgentConnection>, ApiError> {
    let mut connections = api.storage.config.agent_connections(user_id).await?;
    connections.retain(is_usable);
    Ok(connections)
}

pub async fn list(call: Call) -> Answer {
    let person = call.person().await?;
    let connections = connections_of(&call.api, person.user_id).await?;
    let mut items = Vec::with_capacity(connections.len());
    for connection in connections {
        items.push(AgentAnswer::of(&call.api, connection).await?);
    }

    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn create(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    if !call.api.settings().mcp.enabled {
        return Err(ApiError::conflict("Access for AI is turned off on this server.").reason("ai_access_disabled"));
    }

    let request = call.read::<GrantRequest>().await?;
    let mut connection = request.new_connection(&call.api, &person).await?;
    let key = api_keys::generate(KeyKind::Agent);
    connection.key_hash = Some(key.digest);
    call.api.storage.config.upsert_agent_connection(&connection).await?;
    let answer = AgentAnswer { key: Some(key.token), ..AgentAnswer::of(&call.api, connection).await? };
    answers::created(&format!("{BASE_PATH}/mail/agents/{}", answer.id), &answer)
}

pub async fn change(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    let id = call.path_id("agentId").ok_or_else(unknown_agent)?;
    let config = &call.api.storage.config;
    let is_own = |connection: &AgentConnection| {
        connection.user_id == person.user_id && connection.revoked_at.is_none() && is_usable(connection)
    };
    let mut connection = config.agent_connection(id).await?.filter(is_own).ok_or_else(unknown_agent)?;
    let request = call.read::<GrantRequest>().await?;
    request.apply(&call.api, &person, &mut connection).await?;
    if !config.update_agent_permissions(&connection).await? {
        return Err(unknown_agent());
    }

    answers::ok(&AgentAnswer::of(&call.api, connection).await?)
}

pub async fn remove(call: Call) -> Answer {
    let person = call.person().await?;
    let id = call.path_id("agentId").ok_or_else(unknown_agent)?;
    if !call.api.storage.config.revoke_agent_connection(person.user_id, id, call.api.clock.now()).await? {
        return Err(unknown_agent());
    }

    answers::no_content()
}

pub async fn activity(call: Call) -> Answer {
    let person = call.person().await?;
    let mut query = call.query();
    let agent_id = query.id("agentId");
    let limit = query.number("limit", SHOWN_ACTIVITIES, 1, MAX_ACTIVITIES);
    query.check()?;
    let connections = match agent_id {
        Some(id) => {
            let connection = call.api.storage.config.agent_connection(id).await?;
            let is_own = |connection: &AgentConnection| connection.user_id == person.user_id;
            vec![connection.filter(is_own).ok_or_else(unknown_agent)?]
        }
        None => connections_of(&call.api, person.user_id).await?,
    };
    let mut activities = Vec::new();
    for connection in connections {
        activities.extend(call.api.storage.mail.agent_activity(connection.id, limit).await?);
    }

    activities.sort_unstable_by_key(|activity| Reverse(activity.id));
    activities.truncate(limit);
    let items: Vec<_> = activities.into_iter().map(ActivityAnswer::from).collect();
    answers::ok(&Listing { items, next_cursor: None })
}

fn unknown_agent() -> ApiError {
    ApiError::not_found("AI connection not found.")
}
