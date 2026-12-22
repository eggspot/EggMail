use std::collections::BTreeMap;

use eggmail_core::SecretError;
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::transfer::{ChunkOutcome, TransferChunk, TransferChunkRecord, TransferRow, TransferTable};
use eggmail_storage::{Part, StorageError, StorageErrorKind};

use super::detail::Detail;
use super::export::{extension_of, finished, stored_secret, table_progress};
use super::preflight::some_of;
use super::{SwitchEngine, applied_chunks};
use crate::bundle::{BundleFile, BundleKeys, BundleReader, FileKind, Manifest, body_pack, check_passphrase};
use crate::error::{PortabilityError, Result};
use crate::requests::{BundleAccess, ImportOptions, ImportScope, ImportSummary, Observer};

impl SwitchEngine {
    pub async fn import(
        &self,
        bundle: &BundleAccess,
        options: ImportOptions,
        observer: Observer<'_>,
    ) -> Result<ImportSummary> {
        self.run("import", self.import_now(bundle, options, observer)).await
    }

    async fn import_now(
        &self,
        bundle: &BundleAccess,
        options: ImportOptions,
        observer: Observer<'_>,
    ) -> Result<ImportSummary> {
        check_passphrase(&bundle.passphrase)?;
        let target = self.target()?;
        if !target.keys_protected_at_rest && !options.accepts_unprotected_target {
            return Err(PortabilityError::refused(
                "The target runs with Secrets:KeyProtection=None, so the secrets would be only as safe as its \
                 database. Configure a certificate for the target, or acknowledge this explicitly \
                 (--accept-unprotected-keys).",
            ));
        }

        let reader = BundleReader::open(&bundle.directory).await?;
        let keys = BundleKeys::open(&reader.manifest().secrets, &bundle.passphrase).await?;
        let state = self.require_importable(reader.manifest(), options.scope).await?;
        if options.scope != ImportScope::HistoryOnly {
            for file in reader.manifest().files.iter().filter(|file| !file.is_history()) {
                reader.check(file).await?;
            }
        }

        let transfer = &target.storage.transfer;
        let state = match state {
            Some(state) => state,
            None => {
                let mode = reader.manifest().mode;
                let detail = Detail { bundle: Some(reader.root().to_path_buf()), mode, ..Detail::default() };
                let switch_id = reader.manifest().switch_id;
                let importing = self.state(switch_id, SwitchRole::Target, SwitchStage::Importing, &detail);
                transfer.set_state(&importing).await?;
                importing
            }
        };

        let applied = applied_chunks(transfer, state.switch_id).await?;
        let summary = ImportSummary { switch_id: state.switch_id, ..ImportSummary::default() };
        let mut import = Import { engine: self, reader: &reader, keys, applied, observer, state, summary };
        if options.scope != ImportScope::HistoryOnly {
            for (file, table) in row_files(reader.manifest(), false)? {
                if transfer.has_part(table.part()) {
                    import.apply(file, table).await?;
                }
            }
        }

        import.apply_history(options.scope).await?;
        let Import { summary, .. } = import;
        let (rows, chunks, already) = (summary.rows, summary.chunks, summary.chunks_already_applied);
        let message = format!("Imported {rows} rows in {chunks} chunks ({already} chunks were already applied)");
        self.report(observer, finished("import", message))?;
        Ok(summary)
    }

    async fn require_importable(&self, manifest: &Manifest, scope: ImportScope) -> Result<Option<SwitchState>> {
        let transfer = &self.target()?.storage.transfer;
        let switch_id = manifest.switch_id;
        let Some(state) = transfer.state().await? else {
            if scope == ImportScope::HistoryOnly {
                return Err(PortabilityError::refused(
                    "A history-only import continues a switch that was already imported into this target; there is \
                     none.",
                ));
            }

            let tables = transfer.non_empty_tables().await?;
            if tables.is_empty() {
                return Ok(None);
            }

            return Err(PortabilityError::refused(format!(
                "The target is not empty ({}) and does not carry switch {switch_id}; the import refuses to merge into \
                 existing data.",
                some_of(&tables)
            )));
        };
        if (state.role, state.switch_id) != (SwitchRole::Target, switch_id) {
            return Err(PortabilityError::refused(format!(
                "The target already belongs to switch {} as {} ({}); this bundle is switch {switch_id}.",
                state.switch_id,
                state.role.name(),
                state.stage.name()
            )));
        }

        if state.stage == SwitchStage::Active && scope != ImportScope::HistoryOnly {
            return Err(PortabilityError::refused(
                "The target is already active; only the history (history-only) may still be imported.",
            ));
        }

        Ok(Some(state))
    }
}

struct Import<'a> {
    engine: &'a SwitchEngine,
    reader: &'a BundleReader,
    keys: BundleKeys,
    applied: BTreeMap<String, TransferChunkRecord>,
    observer: Observer<'a>,
    state: SwitchState,
    summary: ImportSummary,
}

impl Import<'_> {
    async fn apply_history(&mut self, scope: ImportScope) -> Result<()> {
        let manifest = self.reader.manifest();
        let history = manifest.history;
        if scope == ImportScope::WithoutHistory {
            if history.is_included {
                self.note(
                    "History was left out of this import; copy it later with a history-only import (before activation, \
                     or after it).",
                );
            }

            return Ok(());
        }

        if !history.is_included {
            self.note("The bundle carries no history (skipped, or the source records none).");
            return Ok(());
        }

        if !self.engine.target()?.storage.transfer.has_part(Part::History) {
            self.note(
                "The target records no per-message history (History:Mode=StatsOnly): history is not carried over and \
                 stays in the read-only source.",
            );
            return Ok(());
        }

        let files = row_files(manifest, true)?;
        self.summary.history_chunks_in_bundle = files.len() as u64;
        for (file, table) in files {
            self.apply(file, table).await?;
            self.summary.history_chunks += 1;
        }

        if !history.is_complete {
            self.note("The history export is incomplete; import again after it finished.");
        }

        Ok(())
    }

    fn note(&mut self, note: &str) {
        self.summary.notes.push(note.to_owned());
    }

    async fn apply(&mut self, file: &BundleFile, table: &'static TransferTable) -> Result<()> {
        if let Some(applied) = self.applied.get(&file.path) {
            if !applied.checksum.eq_ignore_ascii_case(&file.sha256) {
                return Err(PortabilityError::damaged(format!(
                    "{}: the chunk was imported earlier with another checksum; the bundle changed since the import \
                     started",
                    file.path
                )));
            }

            self.summary.chunks_already_applied += 1;
            return Ok(());
        }

        let rows = self.rows_of(file, table).await?;
        self.require_verification_again().await?;
        let chunk = TransferChunk {
            switch_id: self.state.switch_id,
            table,
            chunk_id: file.path.clone(),
            checksum: file.sha256.clone(),
            holds_rows: table.has_hold(),
        };
        let applied = self.engine.target()?.storage.transfer.apply_chunk(chunk, rows).await;
        match applied.map_err(|error| unless_unusable(file, error))? {
            ChunkOutcome::Applied => {
                self.summary.chunks += 1;
                self.summary.rows += file.rows;
            }
            ChunkOutcome::AlreadyApplied => self.summary.chunks_already_applied += 1,
        }

        let phase = if file.is_history() { "import-history" } else { "import" };
        let done = self.summary.chunks + self.summary.chunks_already_applied;
        let message = format!("{}: {} rows", file.path, file.rows);
        let total = self.reader.manifest().files.iter().filter(|file| file.kind == FileKind::Rows).count() as u64;
        self.engine.report(self.observer, table_progress(phase, table, done, total, message))
    }

    async fn require_verification_again(&mut self) -> Result<()> {
        if !matches!(self.state.stage, SwitchStage::Verified | SwitchStage::Confirmed) {
            return Ok(());
        }

        self.state = self.engine.changed(self.state.clone(), SwitchStage::Importing);
        self.engine.target()?.storage.transfer.set_state(&self.state).await?;
        Ok(())
    }

    async fn rows_of(&self, file: &BundleFile, table: &'static TransferTable) -> Result<Vec<TransferRow>> {
        let damaged = |problem: &str| PortabilityError::damaged(format!("{}: {problem}", file.path));
        let lines = self.reader.read(file).await?;
        let lines = std::str::from_utf8(&lines).map_err(|_| damaged("the chunk is not UTF-8 text"))?;
        let mut rows = Vec::new();
        for line in lines.lines() {
            let row = table.row_of_json(line).map_err(|error| damaged(&error.to_string()).caused_by(error))?;
            rows.push(self.protected_again(table, row)?);
        }

        if rows.len() as u64 != file.rows {
            return Err(damaged(&format!("{} rows read, the manifest says {}", rows.len(), file.rows)));
        }

        if table.has_body() {
            let path = file.path.replace(extension_of(FileKind::Rows), extension_of(FileKind::Bodies));
            let listed = self.reader.manifest().file(&path).filter(|file| file.kind == FileKind::Bodies);
            let listed = listed.ok_or_else(|| damaged(&format!("the body pack {path} is not in the manifest")))?;
            let pack = self.reader.read(listed).await?;
            let bodies = body_pack::read(&pack).map_err(|problem| damaged(&format!("{path}: {problem}")))?;
            if bodies.len() != rows.len() {
                return Err(damaged(&format!("{} bodies for {} rows", bodies.len(), rows.len())));
            }

            for (row, body) in rows.iter_mut().zip(bodies) {
                if let Some(body) = body {
                    table.set_body(row, body.to_vec());
                }
            }
        }

        Ok(rows)
    }

    fn protected_again(&self, table: &TransferTable, mut row: TransferRow) -> Result<TransferRow> {
        if let (Some(sealed), Some(purpose)) = (stored_secret(table, &row), table.secret_purpose()) {
            let secret = self.keys.open_secret(sealed, purpose.name())?;
            let protected = self.engine.target()?.secrets.protect(&secret, purpose);
            table.set_secret(&mut row, protected.map_err(cannot_protect)?);
        }

        Ok(row)
    }
}

fn cannot_protect(error: SecretError) -> PortabilityError {
    let message = format!("A secret cannot be protected with the target's key ring: {error}");
    PortabilityError::failed(message).caused_by(error)
}

fn unless_unusable(file: &BundleFile, error: StorageError) -> PortabilityError {
    match error.kind() {
        StorageErrorKind::Conflict(_) | StorageErrorKind::InvalidInput => {
            PortabilityError::damaged(format!("{}: {error}", file.path)).caused_by(error)
        }
        _ => error.into(),
    }
}

pub(super) fn row_files(
    manifest: &Manifest,
    history: bool,
) -> Result<Vec<(&BundleFile, &'static TransferTable)>> {
    let mut files = Vec::new();
    for file in manifest.files.iter().filter(|file| file.kind == FileKind::Rows) {
        let table = known_table(&file.table)?;
        if table.is_split_by_day() == history {
            files.push((file, table));
        }
    }

    files.sort_by_key(|(file, table)| (file.day.as_deref(), order_of(table), file.path.as_str()));
    Ok(files)
}

pub(super) fn known_table(name: &str) -> Result<&'static TransferTable> {
    TransferTable::named(name).ok_or_else(|| {
        PortabilityError::damaged(format!("The manifest names a table this version does not know ('{name}')."))
    })
}

fn order_of(table: &TransferTable) -> Option<usize> {
    TransferTable::all().iter().position(|known| known.name() == table.name())
}

pub(super) fn is_applied(applied: &BTreeMap<String, TransferChunkRecord>, file: &BundleFile) -> bool {
    applied.get(&file.path).is_some_and(|chunk| {
        chunk.checksum.eq_ignore_ascii_case(&file.sha256) && u64::try_from(chunk.rows) == Ok(file.rows)
    })
}
