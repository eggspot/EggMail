use std::collections::BTreeMap;

use eggmail_storage::Part;
use eggmail_storage::records::{SwitchRole, SwitchStage};
use eggmail_storage::transfer::{TransferChunkRecord, TransferTable};
use zeroize::Zeroizing;

use super::export::{finished, stored_secret, table_progress};
use super::import::{is_applied, known_table, row_files};
use super::pages::Pages;
use super::{SwitchEngine, applied_chunks, unsigned};
use crate::bundle::{BundleKeys, BundleReader, BundleTable, Manifest};
use crate::checksum::TableChecksum;
use crate::error::{PortabilityError, Result};
use crate::requests::{BundleAccess, Observer, Progress, TableVerification, VerifyReport};

type Applied = BTreeMap<String, TransferChunkRecord>;

impl SwitchEngine {
    pub async fn verify(&self, bundle: &BundleAccess, observer: Observer<'_>) -> Result<VerifyReport> {
        self.run("verify", self.verify_now(bundle, observer)).await
    }

    async fn verify_now(&self, bundle: &BundleAccess, observer: Observer<'_>) -> Result<VerifyReport> {
        let transfer = &self.target()?.storage.transfer;
        let stages = [SwitchStage::Importing, SwitchStage::Verified, SwitchStage::Confirmed, SwitchStage::Active];
        let state = self.require_state(transfer, SwitchRole::Target, &stages).await?;
        let reader = BundleReader::open(&bundle.directory).await?;
        let manifest = reader.manifest();
        if manifest.switch_id != state.switch_id {
            return Err(PortabilityError::refused(format!(
                "The bundle is switch {}, the target belongs to switch {}.",
                manifest.switch_id, state.switch_id
            )));
        }

        let keys = BundleKeys::open(&manifest.secrets, &bundle.passphrase).await?;
        let message = "Checking the bundle files".to_owned();
        self.report(observer, Progress { phase: "verify", table: None, done: 0, total: 1, message })?;
        let files = reader.check_all().await?;
        let mut report = VerifyReport {
            problems: files.problems,
            files_checked: files.files,
            bytes_checked: files.bytes,
            held_rows: unsigned(transfer.count_held_rows(state.switch_id).await?),
            ..VerifyReport::default()
        };
        let applied = applied_chunks(transfer, state.switch_id).await?;
        let is_active = state.stage == SwitchStage::Active;
        if !is_active {
            self.verify_all_but_history(manifest, &applied, &keys, &mut report, observer).await?;
        }

        self.verify_history(manifest, &applied, is_active, &keys, &mut report, observer).await?;
        if report.is_ok() && state.stage == SwitchStage::Importing {
            transfer.set_state(&self.changed(state, SwitchStage::Verified)).await?;
        }

        let message = if report.is_ok() { "Verified" } else { "Verification found problems" };
        self.report(observer, finished("verify", message.to_owned()))?;
        Ok(report)
    }

    async fn verify_all_but_history(
        &self,
        manifest: &Manifest,
        applied: &Applied,
        keys: &BundleKeys,
        report: &mut VerifyReport,
        observer: Observer<'_>,
    ) -> Result<()> {
        for (file, _) in row_files(manifest, false)? {
            if !is_applied(applied, file) {
                let problem = format!("{}: not imported (or imported with another checksum)", file.path);
                report.problems.push(problem);
            }
        }

        let mut held_rows = 0;
        for expected in &manifest.tables {
            let table = known_table(&expected.name)?;
            if !table.is_split_by_day() {
                held_rows += expected.held_rows;
                self.verify_table(table, expected, keys, report, observer).await?;
            }
        }

        if report.held_rows != held_rows {
            let found = report.held_rows;
            report.problems.push(format!("queue: {found} rows are held in the target, the bundle has {held_rows}"));
        }

        Ok(())
    }

    async fn verify_history(
        &self,
        manifest: &Manifest,
        applied: &Applied,
        is_active: bool,
        keys: &BundleKeys,
        report: &mut VerifyReport,
        observer: Observer<'_>,
    ) -> Result<()> {
        if !manifest.history.is_included {
            return Ok(());
        }

        if !self.target()?.storage.transfer.has_part(Part::History) {
            let note = "The target records no per-message history: history stays in the read-only source.";
            report.notes.push(note.to_owned());
            return Ok(());
        }

        let files = row_files(manifest, true)?;
        report.history_chunks_in_bundle = files.len() as u64;
        for (file, _) in files {
            if is_applied(applied, file) {
                report.history_chunks += 1;
            } else if applied.contains_key(&file.path) {
                report.problems.push(format!("{}: the applied chunk differs from the bundle", file.path));
            }
        }

        let (chunks, in_bundle) = (report.history_chunks, report.history_chunks_in_bundle);
        if chunks < in_bundle || !manifest.history.is_complete {
            let unfinished = if manifest.history.is_complete { "" } else { ", and the export is still incomplete" };
            report
                .notes
                .push(format!("History is not complete yet: {chunks} of {in_bundle} chunks applied{unfinished}."));
            return Ok(());
        }

        if is_active {
            return Ok(());
        }

        for expected in &manifest.tables {
            let table = known_table(&expected.name)?;
            if table.is_split_by_day() {
                self.verify_table(table, expected, keys, report, observer).await?;
            }
        }

        Ok(())
    }

    async fn verify_table(
        &self,
        table: &'static TransferTable,
        expected: &BundleTable,
        keys: &BundleKeys,
        report: &mut VerifyReport,
        observer: Observer<'_>,
    ) -> Result<()> {
        let expected = expected.checksum()?;
        let actual = self.checksum_in_target(table, keys).await?;
        let name = table.name();
        let is_checksum_equal = actual.matches(&expected);
        let are_secrets_equal = expected.secrets.map(|secrets| actual.secrets == Some(secrets));
        if !is_checksum_equal {
            report.problems.push(format!(
                "{name}: {} rows with checksum {} in the target, {} rows with {} in the bundle",
                actual.rows,
                actual.sum.to_hex(),
                expected.rows,
                expected.sum.to_hex()
            ));
        }

        if are_secrets_equal == Some(false) {
            report.problems.push(format!("{name}: the secrets in the target do not match those of the bundle"));
        }

        report.tables.push(TableVerification {
            table: name,
            expected_rows: expected.rows,
            actual_rows: actual.rows,
            is_checksum_equal,
            are_secrets_equal,
        });
        let (done, total) = (report.tables.len() as u64, TransferTable::all().len() as u64);
        self.report(observer, table_progress("verify", table, done, total, format!("{name}: {} rows", actual.rows)))
    }

    async fn checksum_in_target(&self, table: &'static TransferTable, keys: &BundleKeys) -> Result<TableChecksum> {
        let target = self.target()?;
        let mut checksum = TableChecksum::default();
        let mut pages = Pages::of(&target.storage.transfer, table, None);
        loop {
            let rows = pages.next().await?;
            if rows.is_empty() {
                return Ok(checksum);
            }

            for row in &rows {
                let canonical = table.canonical(row)?;
                checksum.add_row(&canonical);
                if let (Some(protected), Some(purpose)) = (stored_secret(table, row), table.secret_purpose())
                    && let Ok(secret) = target.secrets.unprotect(protected, purpose)
                {
                    checksum.add_secret(keys.digest_key(), &canonical, purpose.name(), &Zeroizing::new(secret));
                }
            }
        }
    }
}
