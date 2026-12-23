use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::records::{EndedAgentConnections, MaintenanceReport};
use eggmail_storage::{Storage, StorageError};
use time::OffsetDateTime;
use tokio::time::{MissedTickBehavior, interval};

use crate::api::agents::oauth::tokens::REFRESH_UNUSED_LASTS;
use crate::imports::problem::ImportProblem;

const INTERVAL: Duration = Duration::from_mins(5);
const UNFINISHED_KEPT_FOR: Duration = Duration::from_hours(24);
const ENDED_CONNECTIONS_KEPT_FOR: Duration = Duration::from_hours(90 * 24);
const LOG_SOURCE: &str = "maintenance";

#[derive(Debug, Clone, Default)]
pub struct MaintenanceState {
    pub is_running: bool,
    pub started_at: Option<OffsetDateTime>,
    pub finished_at: Option<OffsetDateTime>,
    pub problem: Option<&'static str>,
    pub reports: Vec<MaintenanceReport>,
}

pub struct Maintenance {
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    requested: Mutex<MaintenanceState>,
}

impl Maintenance {
    pub fn new(storage: Arc<Storage>, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self { storage, clock, log, requested: Mutex::default() }
    }

    pub async fn run(&self) {
        let mut ticks = interval(INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Ok(reports) = self.run_once().await {
                self.describe(&reports);
            }
        }
    }

    pub fn start(self: &Arc<Self>) -> bool {
        {
            let mut requested = self.lock();
            if requested.is_running {
                return false;
            }

            requested.is_running = true;
            requested.started_at = Some(self.clock.now());
            requested.finished_at = None;
            requested.problem = None;
        }

        let maintenance = Arc::clone(self);
        tokio::spawn(async move {
            let result = maintenance.run_once().await;
            let mut requested = maintenance.lock();
            requested.is_running = false;
            requested.finished_at = Some(maintenance.clock.now());
            requested.problem = result.is_err().then_some("The maintenance run failed; see the server log.");
            requested.reports = result.unwrap_or_default();
        });
        true
    }

    pub fn state(&self) -> MaintenanceState {
        self.lock().clone()
    }

    async fn run_once(&self) -> Result<Vec<MaintenanceReport>, StorageError> {
        let (config, now) = (&self.storage.config, self.clock.now());
        let not_continued = ImportProblem::NotContinued.name();
        self.report("closing abandoned imports", config.close_abandoned_mail_imports(not_continued, now).await);
        self.report("deleting expired access tokens", config.delete_expired_access_tokens(now).await);
        self.report("deleting expired codes of AI connections", config.delete_expired_oauth_codes(now).await);
        let requests = config.delete_expired_gateway_link_requests(now).await;
        self.report("deleting expired requests of servers to be linked", requests);
        let ended = EndedAgentConnections {
            revoked_before: now - ENDED_CONNECTIONS_KEPT_FOR,
            unfinished_before: now - UNFINISHED_KEPT_FOR,
            unused_before: now - REFRESH_UNUSED_LASTS,
        };
        self.report("deleting ended AI connections", config.delete_ended_agent_connections(ended).await);
        let clients = config.delete_unused_oauth_clients(now - UNFINISHED_KEPT_FOR).await;
        self.report("deleting unused AI applications", clients);

        let result = self.storage.maintenance.run(self.clock.now()).await;
        if let Err(error) = &result {
            self.log.write(LogLevel::Error, LOG_SOURCE, "maintenance run failed", Some(error));
        }

        result
    }

    fn report<T>(&self, work: &str, result: Result<T, StorageError>) {
        if let Err(error) = result {
            self.log.write(LogLevel::Error, LOG_SOURCE, &format!("{work} failed"), Some(&error));
        }
    }

    fn describe(&self, reports: &[MaintenanceReport]) {
        for report in reports.iter().filter(|report| report.rows > 0) {
            let message = format!("{}: {} rows in {} ms", report.job, report.rows, report.duration.as_millis());
            self.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        }
    }

    fn lock(&self) -> MutexGuard<'_, MaintenanceState> {
        self.requested.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
