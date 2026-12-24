pub mod connector;
pub mod copying;
pub mod files;
pub mod folder_plan;
pub mod metrics;
pub mod microsoft;
pub mod places;
pub mod problem;
pub mod progress;
pub mod storing;

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::futures::join_all;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_core::{AbortSignal, BoxFuture, ids};
use eggmail_http_client::{HttpClient, SystemHostResolver};
use eggmail_smtp_server::MailGate;
use eggmail_storage::Storage;
use eggmail_storage::records::{MailImport, MailImportState, Mailbox, MailboxPermission, MailboxStatus};
use rustls::RootCertStore;
use tokio::time::sleep;

use self::connector::{Connector, MailAccount};
use self::copying::Copying;
use self::microsoft::{MicrosoftEndpoints, MicrosoftSignIn};
use self::problem::{Halt, ImportProblem};
use self::progress::ImportProgress;
use crate::error::Result;
use crate::mailboxes::mail_writer::MailWriter;
use crate::mailboxes::quotas::MailboxQuotas;
use crate::settings::Settings;

pub const PAUSED_FOR_AT_MOST: Duration = Duration::from_hours(7 * 24);
pub const FINISHED_IMPORTS_KEPT: i64 = 50;
pub const MOST_FAILURES: u32 = 40;
pub const SHORTEST_WAIT: Duration = Duration::from_secs(15);
const LONGEST_WAIT: Duration = Duration::from_hours(1);
const LEASE: Duration = Duration::from_mins(15);
const BETWEEN_LOOKS: Duration = Duration::from_secs(2);
const PAUSE_AFTER_FAILURE: Duration = Duration::from_secs(15);
const LOG_SOURCE: &str = "import";

pub struct ImportServices {
    pub storage: Arc<Storage>,
    pub writer: MailWriter,
    pub connector: Connector,
    pub secrets: Arc<dyn SecretProtector>,
    pub mail_gate: MailGate,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub max_message_bytes: u64,
    pub quotas: MailboxQuotas,
    pub max_concurrent: usize,
}

pub struct Imports {
    services: ImportServices,
}

pub struct ImportNetwork {
    pub http: HttpClient,
    pub trusted_roots: Arc<RootCertStore>,
    pub microsoft: Option<MicrosoftEndpoints>,
}

impl Connector {
    pub fn of_settings(settings: &Settings, network: ImportNetwork) -> Result<Self> {
        let ImportNetwork { http, trusted_roots, microsoft } = network;
        let import = &settings.import;
        let endpoints = match microsoft {
            Some(endpoints) => endpoints,
            None => MicrosoftEndpoints::of_tenant(&import.microsoft.tenant)?,
        };
        Ok(Self {
            resolver: Arc::new(SystemHostResolver),
            allowed_networks: import.allowed_networks.clone().into(),
            microsoft: MicrosoftSignIn::of_settings(settings, http, endpoints)?,
            options: connector::options(trusted_roots, settings.smtp.max_message_size)?,
        })
    }
}

impl Imports {
    pub fn new(services: ImportServices) -> Self {
        Self { services }
    }

    pub fn connector(&self) -> &Connector {
        &self.services.connector
    }

    pub fn protect(&self, account: &MailAccount) -> Result<Vec<u8>> {
        let json = serde_json::to_vec(account).expect("an account holds only text, numbers and flags");
        Ok(self.services.secrets.protect(&json, SecretPurpose::ImportConnection)?)
    }

    pub async fn run(&self, stop: AbortSignal) {
        let worker = |_| Box::pin(self.work(stop.clone())) as BoxFuture<'_, ()>;
        join_all((0..self.services.max_concurrent).map(worker)).await;
    }

    async fn work(&self, stop: AbortSignal) {
        let owner = ids::compact(ids::new_id());
        while stop.unless_requested(self.work_or_wait(&owner)).await.is_some() {}
        if let Err(error) = self.services.storage.config.release_mail_import(&owner, None).await {
            self.log(LogLevel::Warning, "an import could not be handed over at the stop", Some(&error));
        }
    }

    async fn work_or_wait(&self, owner: &str) {
        match self.run_once(owner).await {
            Ok(true) => {}
            Ok(false) => sleep(BETWEEN_LOOKS).await,
            Err(error) => {
                self.log(LogLevel::Error, "the state of an import could not be saved", Some(&error));
                sleep(PAUSE_AFTER_FAILURE).await;
            }
        }
    }

    pub async fn run_once(&self, owner: &str) -> Result<bool> {
        let ImportServices { storage, clock, mail_gate, .. } = &self.services;
        if !mail_gate.is_open() {
            return Ok(false);
        }

        let Some(import) = storage.config.claim_mail_import(owner, LEASE, clock.now()).await? else {
            return Ok(false);
        };
        let progress = ImportProgress::parse(&import.progress_json);
        let mut copying = Copying { imports: self, owner, import: &import, progress };
        let ended = copying.run().await;
        let progress = copying.progress;
        self.conclude(owner, &import, progress, ended).await?;
        Ok(true)
    }

    async fn conclude(
        &self,
        owner: &str,
        import: &MailImport,
        mut progress: ImportProgress,
        ended: Result<(), Halt>,
    ) -> Result<()> {
        let ImportServices { storage, clock, .. } = &self.services;
        let (config, now) = (&storage.config, clock.now());
        let (problem, cause) = match &ended {
            Ok(()) => return self.finish(import, None).await,
            Err(Halt::TakenAway) => return Ok(()),
            Err(Halt::ServerNotReady) => return Ok(config.release_mail_import(owner, None).await?),
            Err(halt @ Halt::Problem { problem, .. }) => (*problem, halt.cause()),
        };
        let message = format!("Import {} stopped: {}", ids::compact(import.id), problem.name());
        self.log(LogLevel::Information, &message, cause);
        let is_tried_again = problem.may_pass() && progress.failures < MOST_FAILURES;
        let try_again_at = is_tried_again.then(|| now + wait_after(progress.failures));
        progress.fails_with(problem, try_again_at);
        if !config.save_mail_import_progress(import.id, owner, &progress.to_record(), now + LEASE).await? {
            return Ok(());
        }

        if try_again_at.is_some() {
            config.release_mail_import(owner, try_again_at).await?;
        } else if problem == ImportProblem::MailboxFull {
            config.pause_mail_import(import.id, now + PAUSED_FOR_AT_MOST).await?;
        } else {
            self.finish(import, Some(problem)).await?;
        }

        Ok(())
    }

    pub async fn finish(&self, import: &MailImport, problem: Option<ImportProblem>) -> Result<()> {
        let ImportServices { storage, clock, .. } = &self.services;
        let state = if problem.is_some() { MailImportState::Failed } else { MailImportState::Completed };
        let error = problem.map(ImportProblem::name);
        if storage.config.finish_mail_import(import.id, state, error, clock.now()).await? {
            metrics::FINISHED.add_for(&[import.source.name(), state.name()], 1);
            storage.config.forget_finished_mail_imports(import.mailbox_id, FINISHED_IMPORTS_KEPT).await?;
        }

        Ok(())
    }

    async fn destination_of(&self, import: &MailImport) -> Result<Mailbox, Halt> {
        if !self.services.mail_gate.is_open() {
            return Err(Halt::ServerNotReady);
        }

        let config = &self.services.storage.config;
        let mailbox = config.mailbox(import.mailbox_id).await?;
        let permission = config.mailbox_permission(import.mailbox_id, import.user_id).await?;
        let is_open = permission.is_some_and(|permission| permission.includes(MailboxPermission::Send));
        let mailbox = mailbox.filter(|mailbox| is_open && mailbox.status == MailboxStatus::Active);
        Ok(mailbox.ok_or(ImportProblem::MailboxClosed)?)
    }

    fn account_of(&self, import: &MailImport) -> Result<MailAccount, Halt> {
        let protected = import.connection_protected.as_deref().ok_or(ImportProblem::SignInRefused)?;
        let json = self.services.secrets.unprotect(protected, SecretPurpose::ImportConnection);
        let account = serde_json::from_slice(&json.map_err(crate::error::ServerError::from)?);
        Ok(account.map_err(|_| ImportProblem::SignInRefused)?)
    }

    fn log(&self, level: LogLevel, message: &str, error: Option<&(dyn Error + 'static)>) {
        self.services.log.write(level, LOG_SOURCE, message, error);
    }
}

fn wait_after(failures: u32) -> Duration {
    SHORTEST_WAIT.saturating_mul(2_u32.saturating_pow(failures)).min(LONGEST_WAIT)
}
