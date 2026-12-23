use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use time::OffsetDateTime;
use uuid::Uuid;

use super::gate::SwitchGate;
use super::tables::{TransferRow, TransferTable};
use crate::engine::{Part, Row, Session, SqlBuilder, Statement, Value, Work, values};
use crate::error::{Result, StorageError};
use crate::records::{SwitchRole, SwitchStage, SwitchState};
use crate::stores::config::ConfigStore;
use crate::stores::shared::Shared;

const PAGE_ROWS: usize = 500;
const PAGE_BYTES: i64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct TransferChunk {
    pub switch_id: Uuid,
    pub table: &'static TransferTable,
    pub chunk_id: String,
    pub checksum: String,
    pub holds_rows: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferChunkRecord {
    pub switch_id: Uuid,
    pub chunk_id: String,
    pub table: String,
    pub rows: i64,
    pub checksum: String,
    pub applied_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkOutcome {
    Applied,
    AlreadyApplied,
}

#[derive(Clone)]
pub struct StorageTransfer {
    shared: Arc<Shared>,
    config: ConfigStore,
}

impl StorageTransfer {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { config: ConfigStore::new(Arc::clone(&shared)), shared }
    }

    pub fn gate(&self) -> &SwitchGate {
        &self.shared.gate
    }

    pub fn has_part(&self, part: Part) -> bool {
        part != Part::History || self.shared.options.records_history()
    }

    pub async fn read_page(
        &self,
        table: &'static TransferTable,
        day: Option<i64>,
        after: Option<&TransferRow>,
    ) -> Result<Vec<TransferRow>> {
        let after = after.map(|row| table.key_of(row)).unwrap_or_default();
        self.read(table.part(), (table, day, after), |session, (table, day, after)| {
            Box::pin(read_page(session, table, *day, after))
        })
        .await
    }

    pub async fn count(&self, table: &'static TransferTable, day: Option<i64>) -> Result<i64> {
        self.read(table.part(), (table, day), |session, (table, day)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(format!("SELECT COUNT(*) FROM {} WHERE 1 = 1", table.name()));
                sql.and_if("day = ", *day);
                Ok(session.record(sql.sql(), sql.parameters(), Row::int).await?.unwrap_or(0))
            })
        })
        .await
    }

    pub async fn history_days(&self) -> Result<Vec<i64>> {
        if !self.has_part(Part::History) {
            return Ok(Vec::new());
        }

        let days = self
            .read(Part::History, (), |session, ()| {
                Box::pin(async move {
                    let days: Vec<String> = TransferTable::of_part(Part::History)
                        .map(|table| format!("SELECT DISTINCT day FROM {}", table.name()))
                        .collect();
                    session.records(&days.join(" UNION "), &[], Row::int).await
                })
            })
            .await?;
        Ok(days.into_iter().collect::<BTreeSet<_>>().into_iter().collect())
    }

    pub async fn non_empty_tables(&self) -> Result<Vec<&'static str>> {
        let mut names = Vec::new();
        for table in TransferTable::all().iter().filter(|table| self.has_part(table.part())) {
            let has_rows = self
                .read(table.part(), table, |session, table| {
                    Box::pin(async move {
                        let sql = format!("SELECT EXISTS (SELECT 1 FROM {})", table.name());
                        session.record(&sql, &[], Row::flag).await
                    })
                })
                .await?;
            if has_rows == Some(true) {
                names.push(table.name());
            }
        }

        Ok(names)
    }

    pub async fn apply_chunk(&self, chunk: TransferChunk, mut rows: Vec<TransferRow>) -> Result<ChunkOutcome> {
        let part = chunk.table.part();
        self.require(part)?;
        for row in &mut rows {
            chunk.table.prepare_for_import(row, chunk.holds_rows.then_some(chunk.switch_id));
        }

        if let Some(pools) = self.shared.database.as_postgres().filter(|_| chunk.table.is_split_by_day()) {
            let days: BTreeSet<i64> = rows.iter().filter_map(day_of).collect();
            for day in days {
                pools.ensure_day(day).await?;
            }
        }

        let now = self.shared.clock.now();
        let outcome = self
            .shared
            .database
            .write(part, (chunk, rows, now), |session, (chunk, rows, now)| {
                Box::pin(apply_chunk(session, chunk, rows, *now))
            })
            .await?;
        self.note_change(part);
        Ok(outcome)
    }

    pub async fn applied_chunks(&self, switch_id: Uuid, part: Part) -> Result<Vec<TransferChunkRecord>> {
        if !self.has_part(part) {
            return Ok(Vec::new());
        }

        let mut chunks = self
            .read(part, (switch_id, part), |session, (switch_id, part)| {
                Box::pin(async move {
                    let sql = format!(
                        "SELECT switch_id, chunk_id, table_name, rows, checksum, applied_at FROM {} \
                         WHERE switch_id = $1",
                        chunk_table(*part)
                    );
                    session.records(&sql, &values![*switch_id], read_chunk).await
                })
            })
            .await?;
        chunks.sort_by(|a, b| a.chunk_id.cmp(&b.chunk_id));
        Ok(chunks)
    }

    pub async fn discard_imported(&self, switch_id: Uuid) -> Result<()> {
        for part in Part::ALL.into_iter().filter(|part| self.has_part(*part)) {
            self.shared
                .database
                .write(part, (switch_id, part), |session, (switch_id, part)| {
                    Box::pin(async move {
                        for table in TransferTable::of_part(*part).rev() {
                            session.execute(&format!("DELETE FROM {}", table.name()), &[]).await?;
                        }

                        let sql = format!("DELETE FROM {} WHERE switch_id = $1", chunk_table(*part));
                        session.execute(&sql, &values![*switch_id]).await.map(drop)
                    })
                })
                .await?;
            self.note_change(part);
        }

        Ok(())
    }

    pub async fn state(&self) -> Result<Option<SwitchState>> {
        let state = self.config.switch_state().await?;
        self.shared.gate.apply(state.as_ref());
        Ok(state)
    }

    pub async fn set_state(&self, state: &SwitchState) -> Result<()> {
        self.config.set_switch_state(state).await
    }

    pub async fn advance_state(&self, state: &SwitchState, from: SwitchStage) -> Result<bool> {
        self.config.advance_switch_state(state, from).await
    }

    pub async fn clear_state(&self) -> Result<()> {
        self.shared
            .database
            .write(Part::Config, (), |session, ()| {
                Box::pin(async move { session.execute("DELETE FROM switch_state", &[]).await.map(drop) })
            })
            .await?;
        self.shared.gate.apply(None);
        Ok(())
    }

    pub async fn activate_confirmed_target(&self, now: OffsetDateTime) -> Result<Option<SwitchState>> {
        let state = self.state().await?;
        let is_confirmed =
            |state: &SwitchState| (state.role, state.stage) == (SwitchRole::Target, SwitchStage::Confirmed);
        let Some(confirmed) = state.filter(is_confirmed) else {
            return Ok(None);
        };
        self.release_queue(confirmed.switch_id).await?;
        let active = SwitchState { stage: SwitchStage::Active, updated_at: now, ..confirmed };
        self.set_state(&active).await?;
        Ok(Some(active))
    }

    pub async fn hold_queue(&self, switch_id: Uuid) -> Result<u64> {
        self.change_holds(switch_id, TransferTable::hold_sql).await
    }

    pub async fn release_queue(&self, switch_id: Uuid) -> Result<u64> {
        self.change_holds(switch_id, TransferTable::release_sql).await
    }

    pub async fn count_held_rows(&self, switch_id: Uuid) -> Result<i64> {
        self.read(Part::Queue, switch_id, |session, switch_id| {
            Box::pin(async move {
                let mut held = 0;
                for sql in TransferTable::of_part(Part::Queue).filter_map(TransferTable::count_held_sql) {
                    held += session.record(&sql, &values![*switch_id], Row::int).await?.unwrap_or(0);
                }

                Ok(held)
            })
        })
        .await
    }

    async fn change_holds(&self, switch_id: Uuid, sql_of: fn(&TransferTable) -> Option<String>) -> Result<u64> {
        self.shared
            .database
            .write(Part::Queue, switch_id, move |session, switch_id| {
                Box::pin(async move {
                    let mut changed = 0;
                    for sql in TransferTable::of_part(Part::Queue).filter_map(sql_of) {
                        changed += session.execute(&sql, &values![*switch_id]).await?;
                    }

                    Ok(changed)
                })
            })
            .await
    }

    async fn read<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        self.require(part)?;
        match self.shared.database.as_postgres() {
            Some(pools) => work(&mut pools.as_runtime().await?, &input).await,
            None => self.shared.database.read(part, input, work).await,
        }
    }

    fn require(&self, part: Part) -> Result<()> {
        if self.has_part(part) {
            return Ok(());
        }

        Err(StorageError::invalid_input(format!(
            "This store has no {} part (history is not recorded under History:Mode=StatsOnly).",
            part.name()
        )))
    }

    fn note_change(&self, part: Part) {
        if part == Part::Config {
            self.shared.webhook_endpoint_version.fetch_add(1, Ordering::AcqRel);
        }
    }
}

fn chunk_table(part: Part) -> String {
    format!("transfer_chunk_{}", part.name())
}

fn day_of(row: &TransferRow) -> Option<i64> {
    match row.cells.first() {
        Some(Value::Int(day)) => Some(*day),
        _ => None,
    }
}

async fn read_page(
    session: &mut Session,
    table: &'static TransferTable,
    day: Option<i64>,
    after: &[Value<'static>],
) -> Result<Vec<TransferRow>> {
    let key = table.key().join(", ");
    let selecting = |columns: &str, limit: usize| {
        let mut sql = SqlBuilder::new(format!("SELECT {columns} FROM {} WHERE 1 = 1", table.name()));
        sql.and_if("day = ", day);
        if !after.is_empty() {
            sql.push(&format!(" AND ({key}) > ("));
            for (position, value) in after.iter().enumerate() {
                sql.push(if position > 0 { ", " } else { "" }).bind(value.clone());
            }

            sql.push(")");
        }

        sql.push(&format!(" ORDER BY {key} LIMIT ")).bind(limit);
        sql
    };
    let mut limit = PAGE_ROWS;
    if let Some(body) = table.body_column() {
        let lengths = selecting(&format!("octet_length({body})"), PAGE_ROWS);
        limit = rows_that_fit(&session.records(lengths.sql(), lengths.parameters(), Row::int).await?);
        if limit == 0 {
            return Ok(Vec::new());
        }
    }

    let columns: Vec<&str> = table.columns().iter().map(|column| column.name).collect();
    let rows = selecting(&columns.join(", "), limit);
    session.records(rows.sql(), rows.parameters(), |row| table.read(row)).await
}

fn rows_that_fit(lengths: &[i64]) -> usize {
    let mut total = 0;
    let too_many = lengths.iter().skip(1).position(|length| {
        total += length;
        total + lengths[0] > PAGE_BYTES
    });
    too_many.map_or(lengths.len(), |position| position + 1)
}

async fn apply_chunk(
    session: &mut Session,
    chunk: &TransferChunk,
    rows: &[TransferRow],
    now: OffsetDateTime,
) -> Result<ChunkOutcome> {
    let chunks = chunk_table(chunk.table.part());
    let find = format!("SELECT checksum FROM {chunks} WHERE switch_id = $1 AND chunk_id = $2");
    let applied = session.record(&find, &values![chunk.switch_id, &chunk.chunk_id], Row::text).await?;
    if let Some(applied) = applied {
        if applied.eq_ignore_ascii_case(&chunk.checksum) {
            return Ok(ChunkOutcome::AlreadyApplied);
        }

        return Err(StorageError::conflict(format!(
            "Chunk {} was applied before with a different checksum ({applied}, now {}); the bundle changed after the \
             import started.",
            chunk.chunk_id, chunk.checksum
        )));
    }

    let insert = chunk.table.insert_sql();
    let mut statements: Vec<Statement<'_>> =
        rows.iter().map(|row| Statement::new(insert.as_str(), chunk.table.insert_values(row))).collect();
    statements.push(Statement::new(
        format!(
            "INSERT INTO {chunks} (switch_id, chunk_id, table_name, rows, checksum, applied_at) \
             VALUES ($1, $2, $3, $4, $5, $6)"
        ),
        values![chunk.switch_id, &chunk.chunk_id, chunk.table.name(), rows.len(), &chunk.checksum, now],
    ));
    session.finish(&statements).await?;
    Ok(ChunkOutcome::Applied)
}

fn read_chunk(row: &mut Row) -> Result<TransferChunkRecord> {
    Ok(TransferChunkRecord {
        switch_id: row.id()?,
        chunk_id: row.text()?,
        table: row.text()?,
        rows: row.int()?,
        checksum: row.text()?,
        applied_at: row.time()?,
    })
}
