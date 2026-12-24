use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::{AbortSignal, AbortSwitch, LogLevel, MtaLog};
use eggmail_storage::records::{
    ClaimedInboundAction, InboundActionKind, InboundActionOutcome, InboundActionProgress, InboundActionState,
    InboundClaimLimits, InboundMatchKind, InboundMessage, InboundRoute, InboundWebhookFormat,
};
use eggmail_storage::{Result, Storage, StorageError};
use eggmail_webhooks::WebhookOptions;
use eggmail_webhooks::events::{self, InboundActionFailure};
use time::OffsetDateTime;
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;
use uuid::Uuid;

use super::failure_notices::FailureNotices;
use super::metrics;
use super::result::{ActionResult, ForwardAction};
use super::webhook::WebhookAction;
use crate::inbound::receiver::LOG_SOURCE;
use crate::settings::Settings;
use crate::stored_bodies::{BodyUnavailable, StoredBodies};

const RECORDING_LIMIT: Duration = Duration::from_secs(5);
const TIME_TO_FINISH_WHEN_STOPPING: Duration = Duration::from_secs(5);
const POLL_WHEN_SWITCHED_OFF: Duration = Duration::from_secs(30);
const SAMPLED_STATES: [(InboundActionState, Duration); 2] =
    [(InboundActionState::Pending, Duration::from_secs(15)), (InboundActionState::Failed, Duration::from_mins(5))];

#[derive(Debug, Clone)]
pub struct ActionRunnerOptions {
    pub receives_mail: bool,
    pub max_running: usize,
    pub max_running_per_tenant: usize,
    pub poll_interval: Duration,
    pub lease: Duration,
    pub retry_delays: Vec<Duration>,
    pub time_to_finish: Duration,
}

impl ActionRunnerOptions {
    pub fn of_settings(settings: &Settings) -> Self {
        let actions = &settings.inbound.actions;
        let has_own_delays = !actions.retry_delays.is_empty();
        Self {
            receives_mail: settings.inbound.enabled,
            max_running: actions.max_running,
            max_running_per_tenant: actions.max_running_per_tenant,
            poll_interval: actions.poll_interval,
            lease: actions.lease,
            retry_delays: if has_own_delays {
                actions.retry_delays.clone()
            } else {
                WebhookOptions::default().retry_delays
            },
            time_to_finish: TIME_TO_FINISH_WHEN_STOPPING,
        }
    }

    pub fn max_attempts(&self) -> usize {
        self.retry_delays.len() + 1
    }

    fn delay_after(&self, attempts: i64) -> Option<Duration> {
        let index = usize::try_from(attempts.max(1) - 1).unwrap_or(usize::MAX);
        self.retry_delays.get(index).copied()
    }
}

pub struct ActionServices {
    pub storage: Arc<Storage>,
    pub bodies: StoredBodies,
    pub webhook: WebhookAction,
    pub forwarder: Arc<dyn ForwardAction>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
}

pub struct ActionRunner {
    services: ActionServices,
    options: ActionRunnerOptions,
    owner: String,
    wake: Notify,
    is_paused: AtomicBool,
    running: watch::Sender<HashMap<Uuid, usize>>,
    claiming: tokio::sync::Mutex<()>,
    abort: Mutex<AbortSwitch>,
    notices: FailureNotices,
    counts: Mutex<BTreeMap<InboundActionState, Sample>>,
}

#[derive(Clone, Copy)]
struct Sample {
    count: Option<i64>,
    taken_at: Duration,
}

struct RunningAction {
    runner: Arc<ActionRunner>,
    tenant_id: Uuid,
}

impl RunningAction {
    fn of(runner: &Arc<ActionRunner>, tenant_id: Uuid) -> Self {
        runner.running.send_modify(|running| *running.entry(tenant_id).or_default() += 1);
        Self { runner: Arc::clone(runner), tenant_id }
    }
}

impl Drop for RunningAction {
    fn drop(&mut self) {
        self.runner.running.send_modify(|running| {
            if let Some(count) = running.get_mut(&self.tenant_id) {
                *count -= 1;
            }

            running.retain(|_, count| *count > 0);
        });
        self.runner.wake();
    }
}

struct Attempt {
    kind: InboundActionKind,
    result: ActionResult,
}

impl ActionRunner {
    pub fn new(services: ActionServices, options: ActionRunnerOptions) -> Arc<Self> {
        Arc::new(Self {
            services,
            options,
            owner: format!("inbound-{}", Uuid::new_v4().simple()),
            wake: Notify::new(),
            is_paused: AtomicBool::new(false),
            running: watch::Sender::default(),
            claiming: tokio::sync::Mutex::default(),
            abort: Mutex::default(),
            notices: FailureNotices::default(),
            counts: Mutex::default(),
        })
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn pause(&self) {
        self.is_paused.store(true, Ordering::Release);
    }

    pub fn resume(&self) {
        self.is_paused.store(false, Ordering::Release);
        self.wake();
    }

    pub fn counts(&self) -> Vec<(InboundActionState, i64)> {
        self.lock_counts().iter().filter_map(|(state, sample)| Some((*state, sample.count?))).collect()
    }

    pub async fn quiesce(&self, time_to_finish: Duration) -> Result<()> {
        self.pause();
        drop(self.claiming.lock().await);
        if timeout(time_to_finish, self.until_nothing_runs()).await.is_err() {
            std::mem::take(&mut *self.lock_abort()).abort();
            self.until_nothing_runs().await;
        }

        self.services.storage.inbound.release_owned_leases(&self.owner).await.map(drop)
    }

    pub async fn run(self: &Arc<Self>, stop: impl Future<Output = ()> + Send) {
        tokio::select! {
            () = stop => {}
            never = self.look_for_work() => match never {},
        }
        if let Err(error) = self.quiesce(self.options.time_to_finish).await {
            let text = "could not release the claimed route actions; they are taken over when their lease runs out";
            self.log(LogLevel::Warning, text, Some(&error));
        }
    }

    pub async fn run_due(self: &Arc<Self>) -> Result<usize> {
        let started = self.start_due().await?;
        let count = started.len();
        for action in started {
            if let Err(error) = action.await {
                self.log(LogLevel::Error, "a route action ended unexpectedly", Some(&error));
            }
        }

        Ok(count)
    }

    async fn look_for_work(self: &Arc<Self>) -> Infallible {
        loop {
            self.sample_counts().await;
            let started = self.start_due().await.map(|started| started.len()).unwrap_or_else(|error| {
                self.log(LogLevel::Error, "route actions could not be claimed; trying again", Some(&error));
                0
            });
            if started == 0 || self.running_count() >= self.options.max_running {
                let _ = timeout(self.poll_interval(), self.wake.notified()).await;
            }
        }
    }

    fn poll_interval(&self) -> Duration {
        let interval = self.options.poll_interval;
        if self.options.receives_mail { interval } else { interval.max(POLL_WHEN_SWITCHED_OFF) }
    }

    async fn start_due(self: &Arc<Self>) -> Result<Vec<JoinHandle<()>>> {
        let _claiming = self.claiming.lock().await;
        let free = self.options.max_running.saturating_sub(self.running_count());
        if free == 0 || self.is_paused.load(Ordering::Acquire) {
            return Ok(Vec::new());
        }

        let ActionServices { storage, clock, .. } = &self.services;
        let limits = self.claim_limits();
        let claimed =
            storage.inbound.claim_actions(&self.owner, free, clock.now(), self.options.lease, &limits).await?;
        Ok(claimed.into_iter().map(|claim| self.start(claim)).collect())
    }

    fn claim_limits(&self) -> InboundClaimLimits {
        let max_per_tenant = self.options.max_running_per_tenant;
        let slots_in_use = self.running.borrow().clone();
        let full = slots_in_use.iter().filter(|(_, count)| **count >= max_per_tenant);
        InboundClaimLimits {
            max_per_tenant: Some(max_per_tenant),
            excluded_tenants: full.map(|(tenant_id, _)| *tenant_id).collect(),
            slots_in_use,
        }
    }

    fn start(self: &Arc<Self>, claim: ClaimedInboundAction) -> JoinHandle<()> {
        let running = RunningAction::of(self, claim.message.tenant_id);
        let abort = self.lock_abort().signal();
        tokio::spawn(async move { running.runner.attempt(claim, &abort).await })
    }

    async fn attempt(&self, claim: ClaimedInboundAction, abort: &AbortSignal) {
        let started = self.services.clock.monotonic();
        let ClaimedInboundAction { message, claim_token, .. } = &claim;
        let Some(attempt) = abort.unless_requested(Box::pin(self.carry_out(&claim))).await else {
            return;
        };
        let attempt = attempt.unwrap_or_else(|error| {
            let text = format!("the route action of inbound message {} failed unexpectedly", message.id.simple());
            self.log(LogLevel::Error, &text, Some(&error));
            Attempt { kind: message.action_kind, result: ActionResult::retry("internal_error") }
        });
        let recorded = timeout(RECORDING_LIMIT, self.record(message, *claim_token, &attempt, started)).await;
        let error = match recorded {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error,
            Err(_) => StorageError::unavailable("the storage did not answer in time"),
        };
        let text = format!(
            "the result of inbound message {} could not be recorded; it is retried when its lease runs out",
            message.id.simple()
        );
        self.log(LogLevel::Warning, &text, Some(&error));
    }

    async fn carry_out(&self, claim: &ClaimedInboundAction) -> Result<Attempt> {
        let ClaimedInboundAction { message, raw, .. } = claim;
        let ActionServices { storage, bodies, webhook, forwarder, .. } = &self.services;
        let unrouted = |result| Ok(Attempt { kind: message.action_kind, result });
        if usize::try_from(message.action_attempts).is_ok_and(|attempts| attempts > self.options.max_attempts()) {
            return unrouted(ActionResult::Failed("attempts_exhausted"));
        }

        if !self.options.receives_mail {
            return unrouted(ActionResult::retry("inbound_disabled"));
        }

        match storage.config.tenant(message.tenant_id).await? {
            None => return unrouted(ActionResult::Failed("tenant_missing")),
            Some(tenant) if !tenant.enabled => return unrouted(ActionResult::retry("tenant_suspended")),
            Some(_) => {}
        }

        let route = match message.route_id {
            Some(route_id) => storage.config.inbound_route(message.tenant_id, route_id).await?,
            None => forward_of(message),
        };
        let Some(route) = route else {
            return unrouted(ActionResult::Failed("route_deleted"));
        };
        let routed = |result| Ok(Attempt { kind: route.action_kind, result });
        let is_forward = match route.action_kind {
            InboundActionKind::Store => return routed(ActionResult::NothingToDo("route_is_now_store")),
            InboundActionKind::Discard => return routed(ActionResult::NothingToDo("route_is_now_discard")),
            InboundActionKind::Gateway | InboundActionKind::Quarantine => {
                return routed(ActionResult::Failed("action_not_supported"));
            }
            InboundActionKind::Forward => true,
            InboundActionKind::Webhook => false,
        };
        let Some(raw) = raw.clone() else {
            return routed(ActionResult::Failed("body_missing"));
        };
        let raw = match bodies.read(raw).await {
            Ok(raw) => raw,
            Err(BodyUnavailable::Missing) => return routed(ActionResult::Failed("body_missing")),
            Err(BodyUnavailable::Unreachable) => return routed(ActionResult::retry("object_storage_unreachable")),
        };
        let result = if is_forward {
            forwarder.forward(message, &route, &raw).await?
        } else {
            webhook.run(message, &route, &raw).await?
        };
        routed(result)
    }

    async fn record(
        &self,
        message: &InboundMessage,
        claim_token: i64,
        attempt: &Attempt,
        started: Duration,
    ) -> Result<()> {
        let ActionServices { storage, clock, .. } = &self.services;
        let Attempt { kind, result } = attempt;
        let now = clock.now();
        let progress = self.progress_after(message.action_attempts, result, now);
        let outcome = InboundActionOutcome {
            error: result.error().map(str::to_owned),
            note: result.note().map(str::to_owned),
            forward_message_id: result.forward_message_id(),
            free_body: matches!(result, ActionResult::Forwarded(_)),
            claim_token: Some(claim_token),
            ..InboundActionOutcome::new(progress, now)
        };
        let is_recorded = storage.inbound.complete_action(message.id, &self.owner, outcome).await?;
        metrics::DURATION.record_for(&[kind.name()], clock.elapsed_since(started).as_secs_f64());
        if !is_recorded {
            let text = format!("inbound message {}: the lease is gone, the result is not kept", message.id.simple());
            self.log(LogLevel::Debug, &text, None);
            return Ok(());
        }

        metrics::ATTEMPTS.add_for(&[kind.name(), outcome_name(progress)], 1);
        if progress == InboundActionProgress::Failed {
            self.tell_tenant(message, *kind, result.error().unwrap_or_default(), now).await;
        }

        Ok(())
    }

    fn progress_after(&self, attempts: i64, result: &ActionResult, now: OffsetDateTime) -> InboundActionProgress {
        match result {
            ActionResult::Delivered | ActionResult::Forwarded(_) | ActionResult::NothingToDo(_) => {
                InboundActionProgress::Done
            }
            ActionResult::Failed(_) => InboundActionProgress::Failed,
            ActionResult::Retry { extra_delay, .. } => match self.options.delay_after(attempts) {
                Some(delay) => InboundActionProgress::RetryAt(now + delay + *extra_delay),
                None => InboundActionProgress::Failed,
            },
        }
    }

    async fn tell_tenant(&self, message: &InboundMessage, kind: InboundActionKind, error: &str, now: OffsetDateTime) {
        let ActionServices { storage, clock, .. } = &self.services;
        let attempts = message.action_attempts;
        let text = format!(
            "the route action ({}) of inbound message {} failed for good after {attempts} attempts: {error}",
            kind.name(),
            message.id.simple()
        );
        self.log(LogLevel::Warning, &text, None);
        let left_out = self.notices.left_out_before(message.tenant_id, message.route_id, clock.monotonic());
        let Some(suppressed_events) = left_out else {
            return;
        };
        let failure = InboundActionFailure {
            inbound_id: message.id,
            route_id: message.route_id,
            action: kind.name(),
            error,
            attempts,
            suppressed_events,
        };
        let event = events::inbound_action_failed(&failure, now);
        if let Err(error) = storage.webhooks.enqueue(message.tenant_id, &event, now).await {
            let text = format!("the failure of inbound message {} could not be announced", message.id.simple());
            self.log(LogLevel::Warning, &text, Some(&error));
        }
    }

    async fn sample_counts(&self) {
        if !self.options.receives_mail {
            return;
        }

        let ActionServices { storage, clock, .. } = &self.services;
        for (state, interval) in SAMPLED_STATES {
            let previous = self.lock_counts().get(&state).copied();
            if previous.is_some_and(|sample| clock.elapsed_since(sample.taken_at) < interval) {
                continue;
            }

            let taken_at = clock.monotonic();
            let count = storage.inbound.count_actions(state).await.inspect_err(|error| {
                let text = format!("the {} route actions could not be counted for the metrics", state.name());
                self.log(LogLevel::Warning, &text, Some(error));
            });
            let count = count.ok().or(previous.and_then(|sample| sample.count));
            self.lock_counts().insert(state, Sample { count, taken_at });
        }
    }

    fn running_count(&self) -> usize {
        self.running.borrow().values().sum()
    }

    async fn until_nothing_runs(&self) {
        let mut running = self.running.subscribe();
        let _ = running.wait_for(HashMap::is_empty).await;
    }

    fn lock_abort(&self) -> MutexGuard<'_, AbortSwitch> {
        self.abort.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_counts(&self) -> MutexGuard<'_, BTreeMap<InboundActionState, Sample>> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn log(&self, level: LogLevel, text: &str, error: Option<&(dyn Error + 'static)>) {
        self.services.log.write(level, LOG_SOURCE, text, error);
    }
}

fn outcome_name(progress: InboundActionProgress) -> &'static str {
    match progress {
        InboundActionProgress::Done => "done",
        InboundActionProgress::RetryAt(_) => "retry",
        InboundActionProgress::Failed => "failed",
    }
}

fn forward_of(message: &InboundMessage) -> Option<InboundRoute> {
    let forward_to: Vec<String> = serde_json::from_str(message.action_note.as_deref()?).ok()?;
    (message.action_kind == InboundActionKind::Forward).then(|| InboundRoute {
        id: Uuid::nil(),
        tenant_id: message.tenant_id,
        domain_id: message.domain_id,
        name: "forward".to_owned(),
        order: 0,
        enabled: true,
        match_kind: InboundMatchKind::Address,
        local_part: None,
        plus_addressing: false,
        action_kind: InboundActionKind::Forward,
        webhook_endpoint_id: None,
        webhook_format: InboundWebhookFormat::Json,
        forward_to,
        created_at: message.received_at,
        updated_at: message.received_at,
    })
}
