use std::collections::HashSet;
use std::sync::Arc;

use time::OffsetDateTime;
use uuid::Uuid;

use super::shared::Shared;
use crate::engine::{Dialect, Part, Row, SqlBuilder, Statement, Value, values};
use crate::error::Result;
use crate::instants;
use crate::records::{BodyKind, BodyReference, BodyToMove, ObjectDeletion};

const KEYS_AT_ONCE: usize = 256;

impl BodyKind {
    pub(crate) fn part(self) -> Part {
        match self {
            Self::Retained => Part::History,
            Self::Inbound => Part::Queue,
            Self::Mail => Part::Mail,
        }
    }

    fn table(self) -> &'static str {
        match self {
            Self::Retained => "message_raw_retained",
            Self::Inbound => "inbound_message_raw",
            Self::Mail => "mail_body",
        }
    }

    fn deletions(self) -> &'static str {
        match self {
            Self::Retained => "object_deletion_history",
            Self::Inbound => "object_deletion_queue",
            Self::Mail => "object_deletion_mail",
        }
    }
}

pub(super) fn schedule_deletions<'a>(
    kind: BodyKind,
    delete_after: OffsetDateTime,
    add_condition: impl FnOnce(&mut SqlBuilder<'a>),
) -> Statement<'a> {
    let mut sql = SqlBuilder::new(format!(
        "INSERT INTO {} (object_key, delete_after, attempts) SELECT object_key, CAST(",
        kind.deletions()
    ));
    sql.bind(delete_after)
        .push(" AS timestamptz), 0 FROM ")
        .push(kind.table())
        .push(" WHERE object_key IS NOT NULL AND ");
    add_condition(&mut sql);
    sql.push(" ON CONFLICT DO NOTHING");
    sql.build()
}

impl Shared {
    pub(super) fn delete_objects_after(&self, now: OffsetDateTime) -> OffsetDateTime {
        now + std::time::Duration::from_secs(u64::from(self.options.mail.object_delete_delay_days) * 24 * 60 * 60)
    }

    fn body_kinds(&self) -> impl Iterator<Item = BodyKind> {
        let keeps_retained = self.dialect() == Dialect::Postgres || self.options.records_history();
        BodyKind::ALL.into_iter().filter(move |kind| *kind != BodyKind::Retained || keeps_retained)
    }
}

#[derive(Clone)]
pub struct ObjectBodyStore {
    shared: Arc<Shared>,
}

impl ObjectBodyStore {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    pub fn kinds(&self) -> Vec<BodyKind> {
        self.shared.body_kinds().collect()
    }

    pub async fn bodies_to_move(&self, kind: BodyKind, max: usize) -> Result<Vec<BodyToMove>> {
        if self.shared.gate.is_closed() || self.shared.body_kinds().all(|kept| kept != kind) {
            return Ok(Vec::new());
        }

        let sql = match kind {
            BodyKind::Retained => {
                "SELECT message_id, message_id, tenant_id, raw FROM message_raw_retained WHERE object_key IS NULL \
                 ORDER BY message_id LIMIT $1"
            }
            BodyKind::Inbound => {
                "SELECT message_id, message_id, tenant_id, raw FROM inbound_message_raw WHERE object_key IS NULL \
                 ORDER BY message_id LIMIT $1"
            }
            BodyKind::Mail => {
                "SELECT b.mailbox_id, b.id, s.tenant_id, b.raw FROM mail_body b \
                 JOIN mail_state s ON s.mailbox_id = b.mailbox_id WHERE b.object_key IS NULL \
                 ORDER BY b.created_at LIMIT $1"
            }
        };
        self.shared
            .database
            .read(kind.part(), max, move |session, max| {
                Box::pin(async move { session.records(sql, &values![*max], |row| read_body(row, kind)).await })
            })
            .await
    }

    pub async fn complete_move(&self, reference: BodyReference, object_key: &str) -> Result<bool> {
        let (key, values): (&str, Vec<Value<'static>>) = match reference {
            BodyReference::Retained { message_id } => {
                ("day = $3 AND message_id = $4", values![instants::day_of(message_id), message_id].into())
            }
            BodyReference::Inbound { message_id } => ("message_id = $3", values![message_id].into()),
            BodyReference::Mail { mailbox_id, body_id } => {
                ("mailbox_id = $3 AND id = $4", values![mailbox_id, body_id].into())
            }
        };
        let kind = reference.kind();
        let keep_header = match kind {
            BodyKind::Mail => format!(", header = {}", self.shared.dialect().header_block_of("raw")),
            BodyKind::Retained | BodyKind::Inbound => String::new(),
        };
        let sql = format!(
            "UPDATE {} SET object_key = $1, raw = $2{keep_header} WHERE {key} AND object_key IS NULL",
            kind.table()
        );
        let mut parameters = vec![Value::from(object_key.to_owned()), Value::from(Vec::<u8>::new())];
        parameters.extend(values);
        self.shared.gate.require_open()?;
        Ok(self.change(kind, sql, parameters).await? > 0)
    }

    pub async fn deletions_due(&self, now: OffsetDateTime, max: usize) -> Result<Vec<ObjectDeletion>> {
        let mut due = Vec::new();
        if self.shared.gate.is_closed() {
            return Ok(due);
        }

        for kind in self.shared.body_kinds() {
            let sql = format!(
                "SELECT object_key, attempts FROM {} WHERE delete_after <= $1 ORDER BY delete_after, object_key \
                 LIMIT $2",
                kind.deletions()
            );
            let found = self
                .shared
                .database
                .read(kind.part(), (sql, now, max - due.len()), move |session, (sql, now, max)| {
                    Box::pin(async move {
                        let read = |row: &mut Row| {
                            Ok(ObjectDeletion { kind, object_key: row.text()?, attempts: row.int()? })
                        };
                        session.records(sql, &values![*now, *max], read).await
                    })
                })
                .await?;
            due.extend(found);
            if due.len() >= max {
                break;
            }
        }

        Ok(due)
    }

    pub async fn finish_deletion(&self, deletion: &ObjectDeletion) -> Result<()> {
        let sql = format!("DELETE FROM {} WHERE object_key = $1", deletion.kind.deletions());
        self.change(deletion.kind, sql, vec![Value::from(deletion.object_key.clone())]).await.map(drop)
    }

    pub async fn postpone_deletion(&self, deletion: &ObjectDeletion, until: OffsetDateTime) -> Result<()> {
        let sql = format!(
            "UPDATE {} SET delete_after = $2, attempts = attempts + 1 WHERE object_key = $1",
            deletion.kind.deletions()
        );
        let parameters = values![deletion.object_key.clone(), until];
        self.change(deletion.kind, sql, parameters.into()).await.map(drop)
    }

    pub async fn delete_later(&self, kind: BodyKind, object_keys: &[String], at: OffsetDateTime) -> Result<()> {
        self.shared.gate.require_open()?;
        for keys in object_keys.chunks(KEYS_AT_ONCE) {
            let mut sql = SqlBuilder::new(format!(
                "INSERT INTO {} (object_key, delete_after, attempts) VALUES ",
                kind.deletions()
            ));
            for (position, key) in keys.iter().enumerate() {
                sql.push(if position == 0 { "(" } else { ", (" }).bind(key.clone()).push(", ").bind(at).push(", 0)");
            }

            sql.push(" ON CONFLICT DO NOTHING");
            let Statement { sql, parameters } = sql.build();
            self.change(kind, sql.into_owned(), parameters).await?;
        }

        Ok(())
    }

    pub async fn unknown_objects(&self, kind: BodyKind, object_keys: &[String]) -> Result<Vec<String>> {
        let mut known = HashSet::new();
        for keys in object_keys.chunks(KEYS_AT_ONCE) {
            let found = self
                .shared
                .database
                .write(kind.part(), keys.to_vec(), move |session, keys| {
                    Box::pin(async move {
                        let mut query = SqlBuilder::default();
                        for (position, table) in [kind.table(), kind.deletions()].into_iter().enumerate() {
                            let union = if position == 0 { "" } else { " UNION " };
                            query
                                .push(&format!("{union}SELECT object_key FROM {table} WHERE object_key IS NOT NULL "))
                                .push("AND object_key IN ")
                                .in_list::<&String>(&keys.iter().collect::<Vec<_>>());
                        }

                        session.records(query.sql(), query.parameters(), Row::text).await
                    })
                })
                .await?;
            known.extend(found);
        }

        Ok(object_keys.iter().filter(|key| !known.contains(*key)).cloned().collect())
    }

    async fn change(&self, kind: BodyKind, sql: String, parameters: Vec<Value<'static>>) -> Result<u64> {
        self.shared
            .database
            .write(kind.part(), (sql, parameters), |session, (sql, parameters)| {
                Box::pin(session.execute(sql, parameters))
            })
            .await
    }
}

fn read_body(row: &mut Row, kind: BodyKind) -> Result<BodyToMove> {
    let (owner_id, id): (Uuid, Uuid) = (row.id()?, row.id()?);
    let reference = match kind {
        BodyKind::Retained => BodyReference::Retained { message_id: id },
        BodyKind::Inbound => BodyReference::Inbound { message_id: id },
        BodyKind::Mail => BodyReference::Mail { mailbox_id: owner_id, body_id: id },
    };
    Ok(BodyToMove { reference, tenant_id: row.id()?, raw: row.bytes()?.into() })
}
