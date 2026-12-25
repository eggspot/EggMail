use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::metrics::{Counter, Instrument};
use eggmail_storage::records::{ActorKind, AuditEntry};
use eggmail_storage::stores::config::ConfigStore;
use serde_json::{Map, Value};
use uuid::Uuid;

const LOG_SOURCE: &str = "audit";
const LONGEST_NAME: usize = 320;

pub static ENTRIES: Counter =
    Counter::labeled("mta.audit.entries", "{entry}", "Entries of the audit log by result (saved, failed)", &["result"]);
pub static INSTRUMENTS: [Instrument; 1] = [Instrument::Counter(&ENTRIES)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Actor {
    pub kind: ActorKind,
    pub id: Option<Uuid>,
    pub name: String,
    pub address: Option<IpAddr>,
}

impl Actor {
    pub fn server() -> Self {
        Self { kind: ActorKind::Server, id: None, name: "server".to_owned(), address: None }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuditObject {
    pub kind: &'static str,
    pub key: Option<String>,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuditEvent {
    pub tenant_id: Option<Uuid>,
    pub actor: Actor,
    pub action: String,
    pub object: AuditObject,
    pub detail: Map<String, Value>,
}

#[derive(Clone)]
pub struct AuditLog {
    config: ConfigStore,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
}

impl AuditLog {
    pub fn new(config: ConfigStore, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self { config, clock, log }
    }

    pub async fn record(&self, event: AuditEvent) {
        let at = self.clock.now();
        let AuditEvent { tenant_id, actor, action, object, detail } = event;
        let entry = AuditEntry {
            id: ids::new_id_at(at),
            at,
            tenant_id,
            actor_kind: actor.kind,
            actor_id: actor.id,
            actor_name: shortened(&actor.name),
            address: actor.address.map(|address| address.to_string()),
            action,
            object_kind: object.kind.to_owned(),
            object_key: object.key,
            object_name: object.name.as_deref().map(shortened),
            detail_json: Value::Object(detail).to_string(),
        };
        let saved = self.config.add_audit_entry(&entry).await;
        ENTRIES.add_for(&[if saved.is_ok() { "saved" } else { "failed" }], 1);
        if let Err(error) = saved {
            let message = format!("{} by {} could not be written to the audit log", entry.action, entry.actor_name);
            self.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
        }
    }
}

fn shortened(name: &str) -> String {
    name.chars().filter(|character| !character.is_control()).take(LONGEST_NAME).collect()
}
