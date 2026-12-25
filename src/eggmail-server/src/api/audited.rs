use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::extract::MatchedPath;
use axum::response::Response;
use eggmail_storage::records::ActorKind;
use http::request::Parts;
use http::{Method, StatusCode, header};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::BASE_PATH;
use super::authentication::{Caller, Identity, Person};
use super::json::Members;
use crate::audit::{Actor, AuditEvent, AuditObject};

const MOST_FIELDS: usize = 40;
const LONGEST_KEY: usize = 200;
const NOT_CHANGES: [&str; 7] =
    ["/messages", "/session", "/gateway", "/mail/", "/domains/{id}/verify", "/me/sign-in", "/compliance"];
const CHANGES_OF_PEOPLE: [&str; 11] = [
    "/mail/agent",
    "/mail/app-passwords",
    "/mail/linked-servers",
    "/mail/link-requests",
    "/mail/mailboxes/{id}/auto-reply",
    "/mail/mailboxes/{id}/forwarding",
    "/mail/mailboxes/{id}/quarantine",
    "/mail/mailboxes/{id}/rules",
    "/mail/mailboxes/{id}/senders",
    "/mail/moderation",
    "/mail/sharing",
];
const ACTIONS: [&str; 24] = [
    "activate",
    "cancel",
    "confirm",
    "discard",
    "finalize",
    "finish",
    "pause",
    "preflight",
    "release",
    "replay",
    "resend",
    "reset-password",
    "restore",
    "resume",
    "retry",
    "rollback",
    "rotate",
    "rotate-secret",
    "run-again",
    "send",
    "start",
    "switch",
    "test",
    "verify",
];

#[derive(Default)]
pub struct CallNotes(Mutex<Noted>);

#[derive(Default)]
struct Noted {
    actor: Option<Actor>,
    tenant_id: Option<Uuid>,
    object_name: Option<String>,
    detail: Map<String, Value>,
}

impl CallNotes {
    pub fn of(parts: &Parts) -> Option<&Self> {
        parts.extensions.get::<Arc<Self>>().map(AsRef::as_ref)
    }

    pub fn note_caller(&self, caller: &Caller, address: std::net::IpAddr) {
        let mut noted = self.lock();
        noted.actor = Some(actor_of(caller, address));
        noted.tenant_id = noted.tenant_id.or(caller.home_tenant_id);
    }

    pub fn note_person(&self, person: &Person, address: std::net::IpAddr) {
        let mut noted = self.lock();
        let (id, name) = (Some(person.user_id), person.user_name.clone());
        noted.actor = Some(Actor { kind: ActorKind::Person, id, name, address: Some(address) });
        noted.tenant_id = Some(person.tenant.id);
    }

    pub fn note_tenant(&self, tenant_id: Uuid) {
        self.lock().tenant_id = Some(tenant_id);
    }

    pub fn note_object(&self, name: &str) {
        self.lock().object_name = Some(name.to_owned());
    }

    pub fn note_detail(&self, name: &str, value: impl Into<Value>) {
        self.lock().detail.insert(name.to_owned(), value.into());
    }

    pub fn note_fields(&self, body: &[u8]) {
        let names = serde_json::from_slice::<Members<Ignored>>(body).map(|members| members.0).unwrap_or_default();
        let names: Vec<Value> = names.into_iter().take(MOST_FIELDS).map(|(name, _)| name.into()).collect();
        self.note_detail("fields", names);
    }

    pub fn event_of(
        &self,
        method: &Method,
        path: Option<&MatchedPath>,
        asked: &str,
        answer: &Response,
    ) -> Option<AuditEvent> {
        let path = path?.as_str().strip_prefix(BASE_PATH)?;
        if !is_audited(method, path) || !is_done(answer.status()) {
            return None;
        }

        let noted = std::mem::take(&mut *self.lock());
        let location = answer.headers().get(header::LOCATION).and_then(|location| location.to_str().ok());
        let key = match path.rsplit('/').next() {
            Some(last) if !last.starts_with('{') => key_in(path, asked).or_else(|| last_part(location)),
            _ => last_part(Some(asked)),
        };
        Some(AuditEvent {
            tenant_id: noted.tenant_id,
            actor: noted.actor?,
            action: action_of(method, path),
            object: AuditObject { kind: object_kind_of(path), key, name: noted.object_name },
            detail: noted.detail,
        })
    }

    fn lock(&self) -> MutexGuard<'_, Noted> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Ignored;

impl<'de> Deserialize<'de> for Ignored {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        IgnoredAny::deserialize(deserializer).map(|_| Self)
    }
}

pub fn actor_of(caller: &Caller, address: std::net::IpAddr) -> Actor {
    let kind = match &caller.identity {
        Identity::Session(_) => ActorKind::Person,
        Identity::ApiKey(_) => ActorKind::ApiKey,
        Identity::AdminKey(_) => ActorKind::AdminKey,
    };
    Actor { kind, id: caller.id, name: caller.name.clone(), address: Some(address) }
}

pub fn is_audited(method: &Method, path: &str) -> bool {
    let is_change = matches!(*method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE);
    let starts_with = |prefixes: &[&str]| prefixes.iter().any(|prefix| path.starts_with(prefix));
    is_change && (starts_with(&CHANGES_OF_PEOPLE) || !starts_with(&NOT_CHANGES))
}

pub fn action_of(method: &Method, path: &str) -> String {
    let parts: Vec<&str> =
        path.split('/').filter(|part| !part.is_empty() && !part.starts_with('{') && *part != "admin").collect();
    let name = parts.join(".");
    let is_action = parts.last().is_some_and(|last| ACTIONS.contains(last));
    match *method {
        Method::DELETE => format!("{name}.remove"),
        Method::POST if !is_action => format!("{name}.add"),
        Method::POST => name,
        _ => format!("{name}.change"),
    }
}

fn object_kind_of(path: &str) -> &'static str {
    const KINDS: [(&str, &str); 26] = [
        ("/admin/api-keys", "admin_key"),
        ("/admin/certificates", "certificate"),
        ("/admin/linked-servers", "linked_server"),
        ("/admin/relay-routes", "relay_route"),
        ("/admin/sending-addresses", "sending_address"),
        ("/admin/storage", "storage"),
        ("/admin/tenants", "tenant"),
        ("/admin/tls-policies", "tls_policy"),
        ("/admin/users", "person"),
        ("/api-keys", "api_key"),
        ("/domains", "domain"),
        ("/groups", "group"),
        ("/holds", "hold"),
        ("/identity-provider", "identity_provider"),
        ("/inbound", "received_message"),
        ("/mail-rules", "mail_rule"),
        ("/mail/mailboxes", "mailbox"),
        ("/mail/moderation", "received_message"),
        ("/mail/sharing", "calendar"),
        ("/mailboxes", "mailbox"),
        ("/people", "person"),
        ("/policy", "policy"),
        ("/quarantine", "received_message"),
        ("/smtp-credentials", "smtp_credential"),
        ("/suppressions", "suppression"),
        ("/webhooks", "webhook"),
    ];
    KINDS.iter().find(|(prefix, _)| path.starts_with(prefix)).map_or("setting", |(_, kind)| kind)
}

fn is_done(status: StatusCode) -> bool {
    status.is_success()
}

fn key_in(path: &str, asked: &str) -> Option<String> {
    let position = path.split('/').position(|part| part.starts_with('{'))?;
    let asked = asked.strip_prefix(BASE_PATH).unwrap_or(asked);
    asked.split('/').nth(position).and_then(usable_key)
}

fn last_part(address: Option<&str>) -> Option<String> {
    address?.rsplit('/').next().and_then(usable_key)
}

fn usable_key(part: &str) -> Option<String> {
    (!part.is_empty()).then(|| part.chars().take(LONGEST_KEY).collect())
}

#[cfg(test)]
mod tests;
