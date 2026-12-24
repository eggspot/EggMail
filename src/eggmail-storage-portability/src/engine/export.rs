use eggmail_core::timestamps::iso_milliseconds;
use eggmail_storage::Part;
use eggmail_storage::instants::day_start;
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::transfer::{TransferRow, TransferTable};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::detail::Detail;
use super::pages::Pages;
use super::{SwitchEngine, stage_of, tables_without_history, unsigned};
use crate::bundle::body_pack::BodyPack;
use crate::bundle::{
    BundleHistory, BundleKeys, BundleReader, BundleSource, BundleTable, BundleWriter, FORMAT_VERSION, FileKind,
    HISTORY_PREFIX, Manifest, NewFile, check_passphrase,
};
use crate::checksum::TableChecksum;
use crate::effective_settings;
use crate::error::{PortabilityError, Result};
use crate::requests::{BundleAccess, ChunkLimits, ExportSummary, Observer, Progress};

const DATE_LENGTH: usize = "2026-01-01".len();

impl SwitchEngine {
    pub async fn export(
        &self,
        bundle: &BundleAccess,
        skips_history: bool,
        observer: Observer<'_>,
    ) -> Result<ExportSummary> {
        self.run("export", self.export_now(bundle, skips_history, observer)).await
    }

    async fn export_now(
        &self,
        bundle: &BundleAccess,
        skips_history: bool,
        observer: Observer<'_>,
    ) -> Result<ExportSummary> {
        check_passphrase(&bundle.passphrase)?;
        let state = self.fenced_source().await?;
        let storage = &self.source()?.storage;
        let mut detail = Detail::of(Some(&state));
        let records_history = storage.transfer.has_part(Part::History);
        let includes_history = records_history && !skips_history && !detail.skips_history;
        let mut notes = Vec::new();
        let mut writer = if BundleReader::exists_in(&bundle.directory).await? {
            notes.push("Resumed an existing bundle: everything except history was already exported.".to_owned());
            existing_bundle(bundle, &state).await?
        } else {
            self.export_all_but_history(bundle, &state, includes_history, observer).await?
        };
        self.hold_exported_queue(state.switch_id, &writer.manifest).await?;
        if writer.manifest.history.is_included {
            self.export_history(&mut writer, observer).await?;
        } else if records_history {
            notes.push("History was not exported; it stays in the read-only source.".to_owned());
        }

        detail.bundle = Some(writer.root().to_path_buf());
        detail.skips_history = !writer.manifest.history.is_included;
        let exported = self.state(state.switch_id, SwitchRole::Source, SwitchStage::Fenced, &detail);
        storage.transfer.set_state(&exported).await?;
        let (rows, files) = (writer.manifest.rows(), writer.manifest.files.len());
        self.report(observer, finished("export", format!("Exported {rows} rows in {files} files")))?;
        Ok(ExportSummary {
            switch_id: state.switch_id,
            bundle: writer.root().to_path_buf(),
            rows,
            bytes: writer.manifest.bytes(),
            held_rows: unsigned(storage.transfer.count_held_rows(state.switch_id).await?),
            is_history_complete: writer.manifest.history.is_complete,
            notes,
        })
    }

    async fn hold_exported_queue(&self, switch_id: Uuid, manifest: &Manifest) -> Result<()> {
        let transfer = &self.source()?.storage.transfer;
        transfer.hold_queue(switch_id).await?;
        let held_rows = unsigned(transfer.count_held_rows(switch_id).await?);
        let exported: u64 = manifest.tables.iter().map(|table| table.held_rows).sum();
        if held_rows == exported {
            return Ok(());
        }

        Err(PortabilityError::refused(format!(
            "{exported} queued rows were exported but {held_rows} rows are held; the queue changed during the export. \
             Roll back and start again."
        )))
    }

    async fn fenced_source(&self) -> Result<SwitchState> {
        let storage = &self.source()?.storage;
        if !self.fence_when_drained().await? {
            let state = storage.transfer.state().await?;
            if state.as_ref().is_some_and(is_draining) {
                let queue = storage.queue.statistics().await?;
                return Err(PortabilityError::refused(format!(
                    "The queue is not drained yet ({} deliveries remain). Wait for it to empty, or roll back and use \
                     --quiesce.",
                    queue.queued + queue.leased + queue.deferred
                )));
            }

            return Err(PortabilityError::refused(format!(
                "The source is {}; export needs it fenced. Start the switch (drain or quiesce) first.",
                stage_of(state.as_ref())
            )));
        }

        self.require_state(&storage.transfer, SwitchRole::Source, &[SwitchStage::Fenced]).await
    }

    async fn export_all_but_history(
        &self,
        bundle: &BundleAccess,
        state: &SwitchState,
        includes_history: bool,
        observer: Observer<'_>,
    ) -> Result<BundleWriter> {
        let storage = &self.source()?.storage;
        storage.statistics.flush().await?;
        let (secrets, keys) = BundleKeys::create(&bundle.passphrase).await?;
        let options = storage.options();
        let settings = effective_settings::describe(options).into_iter();
        let history = BundleHistory { is_included: includes_history, is_complete: !includes_history, last_day: None };
        let manifest = Manifest {
            format_version: FORMAT_VERSION.to_owned(),
            switch_id: state.switch_id,
            mode: Detail::of(Some(state)).mode,
            created_at: iso_milliseconds(self.services.clock.now()),
            created_by: format!("mta {}", eggmail_core::VERSION),
            source: BundleSource {
                backend: options.backend.name().to_owned(),
                history_mode: options.history.mode.name().to_owned(),
            },
            effective_settings: settings.map(|(key, value)| (key.to_owned(), value)).collect(),
            secrets,
            history,
            tables: Vec::new(),
            files: Vec::new(),
        };
        let mut writer = BundleWriter::create(&bundle.directory, manifest).await?;
        for table in tables_without_history(&storage.transfer) {
            let checksum = self.export_table(&mut writer, table, &keys, observer).await?;
            writer.manifest.put_table(BundleTable::of(table.name(), table.part().name(), &checksum));
        }

        if includes_history {
            for table in TransferTable::of_part(Part::History) {
                let empty = BundleTable::of(table.name(), table.part().name(), &TableChecksum::default());
                writer.manifest.put_table(empty);
            }
        }

        writer.save_manifest().await?;
        Ok(writer)
    }

    async fn export_table(
        &self,
        writer: &mut BundleWriter,
        table: &'static TransferTable,
        keys: &BundleKeys,
        observer: Observer<'_>,
    ) -> Result<TableChecksum> {
        let source = self.source()?;
        let transfer = &source.storage.transfer;
        let total = unsigned(transfer.count(table, None).await?);
        let stem = format!("{}/{}", table.part().name(), table.name());
        let mut chunks = ChunkWriter::new(writer, table, stem, None, self.services.chunk_limits);
        let mut checksum = TableChecksum::default();
        let mut pages = Pages::of(transfer, table, None);
        loop {
            let rows = pages.next().await?;
            if rows.is_empty() {
                break;
            }

            for mut row in rows {
                let canonical = table.canonical(&row)?;
                checksum.add_row(&canonical);
                checksum.held_rows += u64::from(table.is_held(&row));
                if let (Some(secret), Some(purpose)) = (stored_secret(table, &row), table.secret_purpose()) {
                    let secret = source.secrets.unprotect(secret, purpose).map_err(|error| {
                        PortabilityError::refused(format!(
                            "A secret in {} cannot be opened with the source's key ring ({error}). The key ring and \
                             its Secrets:KeyProtection certificate must be available during the export.",
                            table.name()
                        ))
                        .caused_by(error)
                    })?;
                    let secret = Zeroizing::new(secret);
                    checksum.add_secret(keys.digest_key(), &canonical, purpose.name(), &secret);
                    table.set_secret(&mut row, keys.seal(&secret, purpose.name())?);
                }

                chunks.add(&row).await?;
            }

            let message = format!("{}: {} of {total} rows", table.name(), checksum.rows);
            self.report(observer, table_progress("export", table, checksum.rows, total, message))?;
        }

        chunks.finish().await?;
        let message = format!("{}: {} rows", table.name(), checksum.rows);
        self.report(observer, table_progress("export", table, checksum.rows, total, message))?;
        Ok(checksum)
    }

    async fn export_history(&self, writer: &mut BundleWriter, observer: Observer<'_>) -> Result<()> {
        if writer.manifest.history.is_complete {
            return Ok(());
        }

        writer.remove_unlisted_below(HISTORY_PREFIX).await?;
        let transfer = &self.source()?.storage.transfer;
        let days = transfer.history_days().await?;
        let last_day = writer.manifest.history.last_day;
        let total = days.len() as u64;
        let exported = days.iter().filter(|day| last_day.is_some_and(|last| **day <= last)).count();
        for (done, day) in days.into_iter().enumerate().skip(exported) {
            let mut date = iso_milliseconds(day_start(day));
            date.truncate(DATE_LENGTH);
            for table in TransferTable::of_part(Part::History) {
                let saved = writer.manifest.tables.iter().find(|saved| saved.name == table.name());
                let mut checksum = saved.map(BundleTable::checksum).transpose()?.unwrap_or_default();
                let stem = format!("{HISTORY_PREFIX}{}/{date}", table.name());
                let limits = self.services.chunk_limits;
                let mut chunks = ChunkWriter::new(writer, table, stem, Some(date.clone()), limits);
                let mut pages = Pages::of(transfer, table, Some(day));
                loop {
                    let rows = pages.next().await?;
                    if rows.is_empty() {
                        break;
                    }

                    for row in &rows {
                        checksum.add_row(&table.canonical(row)?);
                        chunks.add(row).await?;
                    }
                }

                chunks.finish().await?;
                writer.manifest.put_table(BundleTable::of(table.name(), table.part().name(), &checksum));
            }

            writer.manifest.history.last_day = Some(day);
            writer.save_manifest().await?;
            let done = done as u64 + 1;
            let message = format!("History day {date} exported ({done} of {total} days)");
            self.report(observer, Progress { phase: "export-history", table: None, done, total, message })?;
        }

        writer.manifest.history.is_complete = true;
        writer.save_manifest().await
    }
}

async fn existing_bundle(bundle: &BundleAccess, state: &SwitchState) -> Result<BundleWriter> {
    let reader = BundleReader::open(&bundle.directory).await?;
    let manifest = reader.manifest();
    if manifest.switch_id != state.switch_id {
        return Err(PortabilityError::refused(format!(
            "'{}' holds a bundle of another switch ({}); use an empty directory.",
            reader.root().display(),
            manifest.switch_id
        )));
    }

    BundleKeys::open(&manifest.secrets, &bundle.passphrase).await?;
    Ok(BundleWriter::continuing(reader))
}

fn is_draining(state: &SwitchState) -> bool {
    (state.role, state.stage) == (SwitchRole::Source, SwitchStage::Draining)
}

pub(super) fn stored_secret<'a>(table: &TransferTable, row: &'a TransferRow) -> Option<&'a [u8]> {
    table.secret(row).filter(|secret| !secret.is_empty())
}

pub(super) fn finished(phase: &'static str, message: String) -> Progress {
    Progress { phase, table: None, done: 1, total: 1, message }
}

pub(super) fn table_progress(
    phase: &'static str,
    table: &TransferTable,
    done: u64,
    total: u64,
    message: String,
) -> Progress {
    Progress { phase, table: Some(table.name()), done, total, message }
}

struct ChunkWriter<'a> {
    bundle: &'a mut BundleWriter,
    table: &'static TransferTable,
    stem: String,
    day: Option<String>,
    limits: ChunkLimits,
    number: u32,
    lines: Vec<u8>,
    bodies: BodyPack,
    rows: u64,
}

impl<'a> ChunkWriter<'a> {
    fn new(
        bundle: &'a mut BundleWriter,
        table: &'static TransferTable,
        stem: String,
        day: Option<String>,
        limits: ChunkLimits,
    ) -> Self {
        let (lines, bodies) = (Vec::new(), BodyPack::default());
        Self { bundle, table, stem, day, limits, number: 0, lines, bodies, rows: 0 }
    }

    async fn add(&mut self, row: &TransferRow) -> Result<()> {
        self.lines.extend_from_slice(self.table.to_json(row)?.as_bytes());
        self.lines.push(b'\n');
        self.rows += 1;
        if self.table.has_body() {
            self.bodies.add(self.table.body(row));
        }

        let is_full = self.rows >= self.limits.rows || self.lines.len() + self.bodies.len() >= self.limits.bytes;
        if is_full { self.write().await } else { Ok(()) }
    }

    async fn finish(mut self) -> Result<()> {
        if self.rows > 0 { self.write().await } else { Ok(()) }
    }

    async fn write(&mut self) -> Result<()> {
        self.number += 1;
        let rows = std::mem::take(&mut self.rows);
        if self.table.has_body() {
            let bodies = std::mem::take(&mut self.bodies).into_bytes();
            self.write_file(FileKind::Bodies, rows, bodies).await?;
        }

        let lines = std::mem::take(&mut self.lines);
        self.write_file(FileKind::Rows, rows, lines).await
    }

    async fn write_file(&mut self, kind: FileKind, rows: u64, content: Vec<u8>) -> Result<()> {
        let path = format!("{}.{:05}.{}", self.stem, self.number, extension_of(kind));
        let table = self.table.name().to_owned();
        self.bundle.add(NewFile { path, kind, table, day: self.day.clone(), rows, content }).await
    }
}

pub(super) fn extension_of(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Rows => "ndjson",
        FileKind::Bodies => "bodies",
    }
}
