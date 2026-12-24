use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock, LogLevel, MtaLog};
use eggmail_smtp_server::MailGate;
use eggmail_storage::Storage;
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage_portability::{ChunkLimits, EngineServices, SwitchEndpoint, SwitchEngine, SwitchHost};
use tokio::sync::Mutex;
use tokio::time::sleep;
use uuid::Uuid;

use super::LOG_SOURCE;
use crate::error::{Result, ServerError};
use crate::inbound::actions::runner::ActionRunner;
use crate::runtime::outbound::Outbound;
use crate::startup::gate::StartMode;

const TIME_BETWEEN_LOOKS: Duration = Duration::from_secs(5);

type SwitchPosition = (Uuid, SwitchStage);

pub struct SwitchControl {
    start_mode: StartMode,
    mail_gate: MailGate,
    outbound: Arc<Outbound>,
    actions: Arc<ActionRunner>,
    log: Arc<dyn MtaLog>,
    finishing: Mutex<()>,
    followed: Mutex<Option<SwitchPosition>>,
}

impl SwitchControl {
    pub fn new(
        start_mode: StartMode,
        mail_gate: MailGate,
        outbound: Arc<Outbound>,
        actions: Arc<ActionRunner>,
        log: Arc<dyn MtaLog>,
    ) -> Self {
        if !start_mode.accepts_mail() {
            mail_gate.close();
        }

        Self { start_mode, mail_gate, outbound, actions, log, finishing: Mutex::default(), followed: Mutex::default() }
    }

    pub async fn follow(&self, state: Option<&SwitchState>, quiesce_timeout: Duration) -> Result<()> {
        let followed_state = state.filter(|state| state.role == SwitchRole::Source);
        let position = followed_state.map(|state| (state.switch_id, state.stage));
        let mut followed = self.followed.lock().await;
        if position == *followed {
            return Ok(());
        }

        match position {
            Some((id, SwitchStage::Draining)) => {
                self.stop_accepting();
                self.warn(&format!("backend switch {id} is draining this instance: not accepting mail"));
            }
            Some((id, stage @ (SwitchStage::Quiescing | SwitchStage::Fenced | SwitchStage::Finalized))) => {
                self.stop_accepting();
                self.pause_dispatch();
                self.finish_deliveries(quiesce_timeout).await.map_err(|error| {
                    ServerError::new("The deliveries in progress could not be finished.").caused_by(error)
                })?;
                let stage = stage.name().to_lowercase();
                self.warn(&format!(
                    "backend switch {id}: this instance is {stage} and neither accepts nor dispatches mail"
                ));
            }
            _ if followed.is_some() => {
                self.resume_accepting();
                self.resume_dispatch();
                self.warn("the backend switch was called off: this instance works as it did when it started");
            }
            _ => {}
        }

        *followed = position;
        Ok(())
    }

    fn warn(&self, message: &str) {
        self.log.write(LogLevel::Warning, LOG_SOURCE, message, None);
    }
}

impl SwitchHost for SwitchControl {
    fn stop_accepting(&self) {
        self.mail_gate.close();
    }

    fn resume_accepting(&self) {
        if self.start_mode.accepts_mail() {
            self.mail_gate.open();
        }
    }

    fn pause_dispatch(&self) {
        self.outbound.delivery.pause();
        self.actions.pause();
    }

    fn resume_dispatch(&self) {
        if self.start_mode.delivers_mail() {
            self.outbound.delivery.resume();
            self.actions.resume();
        }
    }

    fn finish_deliveries(&self, timeout: Duration) -> BoxFuture<'_, Result<(), Box<dyn Error + Send + Sync>>> {
        Box::pin(async move {
            let _only_one = self.finishing.lock().await;
            self.outbound.delivery.quiesce(timeout).await?;
            self.actions.quiesce(timeout).await?;
            self.outbound.save_state().await;
            Ok(())
        })
    }
}

pub struct SwitchWatcher {
    storage: Arc<Storage>,
    control: Arc<SwitchControl>,
    engine: SwitchEngine,
    quiesce_timeout: Duration,
    log: Arc<dyn MtaLog>,
    following: Mutex<()>,
}

impl SwitchWatcher {
    pub fn new(
        source: SwitchEndpoint,
        control: Arc<SwitchControl>,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
        quiesce_timeout: Duration,
    ) -> Self {
        let services = EngineServices {
            host: Arc::clone(&control) as _,
            activator: None,
            clock,
            log: Arc::clone(&log),
            chunk_limits: ChunkLimits::default(),
        };
        let storage = Arc::clone(&source.storage);
        let engine = SwitchEngine::new(Some(source), None, services);
        Self { storage, control, engine, quiesce_timeout, log, following: Mutex::default() }
    }

    pub async fn run(&self) {
        loop {
            if let Err(error) = self.look().await {
                let message = "reading the backend switch state failed";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }

            sleep(TIME_BETWEEN_LOOKS).await;
        }
    }

    pub async fn look(&self) -> Result<()> {
        let state = self.follow_stored_state().await?;
        if state.is_some_and(|state| (state.role, state.stage) == (SwitchRole::Source, SwitchStage::Draining)) {
            self.engine.advance().await.map_err(ServerError::of)?;
        }

        Ok(())
    }

    pub async fn follow_stored_state(&self) -> Result<Option<SwitchState>> {
        let _in_order = self.following.lock().await;
        let state = self.storage.transfer.state().await?;
        self.control.follow(state.as_ref(), self.quiesce_timeout).await?;
        Ok(state)
    }
}
