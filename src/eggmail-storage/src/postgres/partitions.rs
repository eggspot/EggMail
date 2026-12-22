use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use time::Date;
use time::macros::format_description;

use super::pools::{PostgresPools, end};
use super::{advisory_locks, errors};
use crate::engine::{Row, Session, values};
use crate::error::Result;
use crate::instants;

pub(crate) const TABLES: [&str; 5] =
    ["message_index", "message_recipient", "message_event", "message_content", "message_raw_retained"];
pub(crate) const METADATA_TABLES: [&str; 3] = ["message_index", "message_recipient", "message_event"];
pub(crate) const CONTENT_TABLES: [&str; 2] = ["message_content", "message_raw_retained"];

const ATTACHED: &str = "SELECT p.relname::text, c.relname::text, pg_get_expr(c.relpartbound, c.oid), i.inhdetachpending \
    FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid JOIN pg_class p ON p.oid = i.inhparent \
    WHERE p.relnamespace = 'public'::regnamespace AND p.relname LIKE 'message\\_%'";
const DETACHED: &str = "SELECT c.relname::text FROM pg_class c WHERE c.relkind = 'r' \
    AND c.relnamespace = 'public'::regnamespace AND NOT c.relispartition \
    AND c.relname ~ '^message_(index|recipient|event|content|raw_retained)_p[0-9]{8}$'";
const STATE: &str = "SELECT to_regclass($1::text) IS NOT NULL, \
    EXISTS (SELECT 1 FROM pg_inherits WHERE inhrelid = to_regclass($1::text))";
const HAS_DEFAULT: &str = "SELECT EXISTS (SELECT 1 FROM pg_partitioned_table \
    WHERE partrelid = to_regclass($1::text) AND partdefid <> 0)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DayPartition {
    pub(crate) table: String,
    pub(crate) name: String,
    pub(crate) day: i64,
    pub(crate) is_detach_pending: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct DroppedPartitions {
    pub(crate) rows: i64,
    pub(crate) partitions: usize,
}

pub(crate) struct Partitions {
    known_days: Mutex<HashSet<i64>>,
}

impl Partitions {
    pub(crate) fn new() -> Self {
        Self { known_days: Mutex::default() }
    }

    fn is_known(&self, day: i64) -> bool {
        self.known_days.lock().unwrap_or_else(PoisonError::into_inner).contains(&day)
    }

    fn remember(&self, days: impl IntoIterator<Item = i64>) {
        self.known_days.lock().unwrap_or_else(PoisonError::into_inner).extend(days);
    }

    fn forget(&self, day: i64) {
        self.known_days.lock().unwrap_or_else(PoisonError::into_inner).remove(&day);
    }

    fn forget_all(&self) {
        self.known_days.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

impl PostgresPools {
    pub(crate) async fn ensure_day(&self, day: i64) -> Result<()> {
        if !self.partitions.is_known(day) {
            self.create_partitions(day, day).await?;
        }

        Ok(())
    }

    pub(crate) async fn restore_day(&self, day: i64) -> Result<()> {
        self.partitions.forget_all();
        self.create_partitions(day, day).await.map(drop)
    }

    pub(crate) async fn create_partitions(&self, first_day: i64, last_day: i64) -> Result<usize> {
        let mut session = self.as_owner_together().await?;
        let created = create_missing(&mut session, first_day, last_day).await;
        let created = end(&mut session, created).await?;
        self.partitions.remember(first_day..=last_day);
        Ok(created)
    }

    pub(crate) async fn list_partitions(&self) -> Result<Vec<DayPartition>> {
        let mut session = self.as_owner().await?;
        let found = session.records(ATTACHED, &[], attached_partition).await?;
        Ok(found.into_iter().flatten().collect())
    }

    pub(crate) async fn drop_partitions(&self, tables: &[&str], cutoff_day: i64) -> Result<DroppedPartitions> {
        let is_expired =
            |partition: &DayPartition| tables.contains(&partition.table.as_str()) && partition.day < cutoff_day;
        let mut dropped = DroppedPartitions::default();
        let mut session = self.as_owner().await?;
        let mut expired = self.list_partitions().await?;
        expired.retain(is_expired);
        expired.sort_by_key(|partition| (!partition.is_detach_pending, partition.day));
        for partition in expired {
            if partition.is_detach_pending {
                detach(&mut session, &partition, " FINALIZE").await?;
            } else {
                dropped.rows += count_rows(&mut session, &partition.name).await?;
                let has_default = session.record(HAS_DEFAULT, &values![&partition.table], Row::flag).await?;
                let mode = if has_default == Some(true) { "" } else { " CONCURRENTLY" };
                detach(&mut session, &partition, mode).await?;
            }

            drop_table(&mut session, &partition.name).await?;
            self.partitions.forget(partition.day);
            dropped.partitions += 1;
        }

        for partition in detached_partitions(&mut session).await?.into_iter().filter(is_expired) {
            match count_rows(&mut session, &partition.name).await {
                Ok(rows) => {
                    drop_table(&mut session, &partition.name).await?;
                    dropped.rows += rows;
                    dropped.partitions += 1;
                }
                Err(error) if errors::sql_state(&error) == Some(errors::UNDEFINED_TABLE) => {}
                Err(error) => return Err(error),
            }

            self.partitions.forget(partition.day);
        }

        Ok(dropped)
    }
}

pub(crate) fn name_of(table: &str, day: i64) -> String {
    let date = instants::day_start(day).date();
    format!("{table}_p{:04}{:02}{:02}", date.year(), u8::from(date.month()), date.day())
}

async fn create_missing(session: &mut Session, first_day: i64, last_day: i64) -> Result<usize> {
    session.execute("SELECT pg_advisory_xact_lock($1)", &values![advisory_locks::PARTITIONS]).await?;
    let mut created = 0;
    for day in first_day..=last_day {
        for table in TABLES {
            let name = name_of(table, day);
            let state = session.record(STATE, &values![&name], |row| Ok((row.flag()?, row.flag()?))).await?;
            let (exists, is_attached) = state.unwrap_or_default();
            if is_attached {
                continue;
            }

            if !exists {
                session
                    .run_script(&format!("CREATE TABLE {name} (LIKE {table} INCLUDING DEFAULTS INCLUDING INDEXES)"))
                    .await?;
            }

            let next_day = day + 1;
            session
                .run_script(&format!(
                    "ALTER TABLE {table} ATTACH PARTITION {name} FOR VALUES FROM ({day}) TO ({next_day})"
                ))
                .await?;
            created += 1;
        }
    }

    Ok(created)
}

async fn detached_partitions(session: &mut Session) -> Result<Vec<DayPartition>> {
    let names = session.records(DETACHED, &[], Row::text).await?;
    Ok(names.into_iter().filter_map(detached_partition).collect())
}

fn detached_partition(name: String) -> Option<DayPartition> {
    let (table, date) = name.rsplit_once("_p")?;
    let date = Date::parse(date, format_description!("[year][month][day]")).ok()?;
    let day = instants::day_number(date.midnight().assume_utc());
    Some(DayPartition { table: table.to_owned(), day, is_detach_pending: false, name })
}

fn attached_partition(row: &mut Row) -> Result<Option<DayPartition>> {
    let (table, name) = (row.text()?, row.text()?);
    let bound = row.opt_text()?;
    let is_detach_pending = row.flag()?;
    let day = bound.as_deref().and_then(first_day_of);
    Ok(day.map(|day| DayPartition { table, name, day, is_detach_pending }))
}

fn first_day_of(bound: &str) -> Option<i64> {
    let (_, rest) = bound.split_once("FROM (")?;
    let (from, _) = rest.split_once(')')?;
    from.trim_matches('\'').parse().ok()
}

async fn count_rows(session: &mut Session, table: &str) -> Result<i64> {
    Ok(session.record(&format!("SELECT count(*) FROM {table}"), &[], Row::int).await?.unwrap_or(0))
}

async fn detach(session: &mut Session, partition: &DayPartition, mode: &str) -> Result<()> {
    let DayPartition { table, name, .. } = partition;
    session.run_script(&format!("ALTER TABLE {table} DETACH PARTITION {name}{mode}")).await
}

async fn drop_table(session: &mut Session, name: &str) -> Result<()> {
    session.run_script(&format!("DROP TABLE IF EXISTS {name}")).await
}

#[cfg(test)]
mod tests;
