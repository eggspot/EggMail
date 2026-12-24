use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::convert::Infallible;
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{AbortSwitch, LogLevel};
use eggmail_policy::InvalidOption;
use eggmail_storage::StorageError;
use eggmail_storage::records::{ClaimedDelivery, DeliveryShares};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

use crate::metrics;
use crate::options::DeliveryOptions;
use crate::processor::DeliveryProcessor;
use crate::sending_addresses::SendingAddresses;
use crate::services::DeliveryServices;

const RETRY_OF_FAILED_REFRESH: Duration = Duration::from_secs(5);
const PAUSE_AFTER_ERROR: Duration = Duration::from_secs(1);
const TIME_TO_FINISH_WHEN_STOPPING: Duration = Duration::from_secs(30);
const RENEWALS_PER_LEASE: u32 = 3;

pub struct DeliveryEngine {
    services: DeliveryServices,
    options: DeliveryOptions,
    processor: DeliveryProcessor,
    wake: Notify,
    is_paused: AtomicBool,
    is_refresh_requested: AtomicBool,
    config_refreshes: AtomicU64,
    pending_groups: watch::Sender<usize>,
    sending_addresses: Arc<SendingAddresses>,
    running_by_tenant: Mutex<HashMap<Uuid, usize>>,
    has_several_tenants: AtomicBool,
    claiming: tokio::sync::Mutex<()>,
    abort: Mutex<AbortSwitch>,
}

#[derive(Default)]
struct Timetable {
    next_refresh: Duration,
    next_expiry_sweep: Duration,
}

struct PendingGroup {
    engine: Arc<DeliveryEngine>,
    tenant_id: Uuid,
}

impl PendingGroup {
    fn of(engine: &Arc<DeliveryEngine>, tenant_id: Uuid) -> Self {
        engine.pending_groups.send_modify(|groups| *groups += 1);
        *engine.lock_running().entry(tenant_id).or_default() += 1;
        Self { engine: Arc::clone(engine), tenant_id }
    }
}

impl Drop for PendingGroup {
    fn drop(&mut self) {
        if let Entry::Occupied(mut running) = self.engine.lock_running().entry(self.tenant_id) {
            *running.get_mut() -= 1;
            if *running.get() == 0 {
                running.remove();
            }
        }

        self.engine.pending_groups.send_modify(|groups| *groups -= 1);
        self.engine.wake();
    }
}

impl DeliveryEngine {
    pub fn new(services: DeliveryServices, options: DeliveryOptions) -> Result<Arc<Self>, InvalidOption> {
        options.validate()?;
        let sending_addresses = Arc::<SendingAddresses>::default();
        Ok(Arc::new(Self {
            processor: DeliveryProcessor::new(services.clone(), &options, Arc::clone(&sending_addresses)),
            sending_addresses,
            services,
            options,
            wake: Notify::new(),
            is_paused: AtomicBool::new(false),
            is_refresh_requested: AtomicBool::new(false),
            config_refreshes: AtomicU64::new(0),
            pending_groups: watch::Sender::new(0),
            running_by_tenant: Mutex::default(),
            has_several_tenants: AtomicBool::new(false),
            claiming: tokio::sync::Mutex::new(()),
            abort: Mutex::new(AbortSwitch::default()),
        }))
    }

    pub fn owner(&self) -> &str {
        &self.options.owner
    }

    pub fn pending_groups(&self) -> usize {
        *self.pending_groups.borrow()
    }

    pub fn is_paused(&self) -> bool {
        self.is_paused.load(Ordering::Acquire)
    }

    pub fn config_refresh_count(&self) -> u64 {
        self.config_refreshes.load(Ordering::Acquire)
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

    pub fn request_config_refresh(&self) {
        self.is_refresh_requested.store(true, Ordering::Release);
        self.wake();
    }

    pub async fn quiesce(&self, timeout: Duration) -> Result<(), StorageError> {
        self.pause();
        drop(self.claiming.lock().await);
        if tokio::time::timeout(timeout, self.until_no_group_is_pending()).await.is_err() {
            let used = std::mem::take(&mut *self.lock_abort());
            used.abort();
            self.until_no_group_is_pending().await;
        }

        self.services.storage.queue.release_owned_leases(&self.options.owner).await.map(drop)
    }

    pub async fn run(self: &Arc<Self>, stop: impl Future<Output = ()> + Send) {
        tokio::select! {
            () = stop => {}
            never = self.schedule() => match never {},
        }
        if let Err(error) = self.quiesce(TIME_TO_FINISH_WHEN_STOPPING).await {
            let message = "could not release the leases of this server; they will expire";
            self.services.log(LogLevel::Warning, message, Some(&error));
        }
    }

    async fn schedule(self: &Arc<Self>) -> Infallible {
        let queue = &self.services.storage.queue;
        if let Err(error) = queue.release_expired_leases(self.services.clock.now()).await {
            self.back_off_after(&error).await;
        }

        let mut timetable = Timetable::default();
        loop {
            match self.look_for_work(&mut timetable).await {
                Ok(true) => {}
                Ok(false) => {
                    let _ = tokio::time::timeout(self.options.idle_poll, self.wake.notified()).await;
                }
                Err(error) => self.back_off_after(&error).await,
            }
        }
    }

    async fn back_off_after(&self, error: &StorageError) {
        self.services.log(LogLevel::Error, "scheduler iteration failed", Some(error));
        tokio::time::sleep(PAUSE_AFTER_ERROR).await;
    }

    async fn look_for_work(self: &Arc<Self>, timetable: &mut Timetable) -> Result<bool, StorageError> {
        let now = self.services.clock.monotonic();
        let is_refresh_requested = self.is_refresh_requested.swap(false, Ordering::AcqRel);
        if is_refresh_requested || now >= timetable.next_refresh {
            let interval = self.options.config_refresh_interval;
            let is_refreshed = self.refresh_config().await;
            let wait = if is_refreshed { interval } else { interval.min(RETRY_OF_FAILED_REFRESH) };
            timetable.next_refresh = now + wait;
        }

        let _claiming = self.claiming.lock().await;
        if self.is_paused() {
            return Ok(false);
        }

        if now >= timetable.next_expiry_sweep {
            timetable.next_expiry_sweep = now + self.options.expiry_sweep_interval;
            self.expire_overdue().await?;
        }

        self.claim_groups().await
    }

    async fn refresh_config(&self) -> bool {
        match self.load_config().await {
            Ok(()) => {
                self.config_refreshes.fetch_add(1, Ordering::AcqRel);
                true
            }
            Err(error) => {
                let message = "could not reload routes and TLS policies; keeping the previous ones";
                self.services.log(LogLevel::Warning, message, Some(&error));
                false
            }
        }
    }

    async fn load_config(&self) -> Result<(), StorageError> {
        let config = &self.services.storage.config;
        self.services.routes.update_relays(config.relay_routes().await?);
        self.services.tls_policies.update(&config.tls_policies().await?);
        self.sending_addresses.load(config).await?;
        let has_several_tenants = config.tenants_after(Uuid::nil(), 2).await?.len() > 1;
        self.has_several_tenants.store(has_several_tenants, Ordering::Release);
        Ok(())
    }

    async fn expire_overdue(&self) -> Result<(), StorageError> {
        let DeliveryOptions { owner, claim_batch_size, .. } = &self.options;
        while !self.is_paused() {
            let now = self.services.clock.now();
            let overdue = self.services.storage.queue.claim_expired(owner, *claim_batch_size, now).await?;
            if overdue.is_empty() {
                break;
            }

            self.processor.expire(&overdue).await;
        }

        Ok(())
    }

    async fn claim_groups(self: &Arc<Self>) -> Result<bool, StorageError> {
        let free = self.options.max_concurrent_groups.saturating_sub(self.pending_groups());
        if free == 0 {
            return Ok(false);
        }

        let clock = &self.services.clock;
        let started = clock.monotonic();
        let claimed = self.claim(free).await?;
        let result = if claimed.is_empty() { "empty" } else { "claimed" };
        metrics::CLAIM_DURATION.record_for(&[result], clock.elapsed_since(started).as_secs_f64());
        if claimed.is_empty() {
            return Ok(false);
        }

        metrics::CLAIMED.add(claimed.len() as u64);
        for group in by_message_and_domain(claimed) {
            self.start(group);
        }

        Ok(true)
    }

    async fn claim(&self, free: usize) -> Result<Vec<ClaimedDelivery>, StorageError> {
        let DeliveryOptions { owner, claim_batch_size, max_concurrent_groups, lease, .. } = &self.options;
        let (queue, now) = (&self.services.storage.queue, self.services.clock.now());
        let max = free.min(*claim_batch_size);
        if !self.has_several_tenants.load(Ordering::Acquire) {
            return queue.claim(owner, max, now, *lease).await;
        }

        let shares = DeliveryShares {
            places: *max_concurrent_groups,
            max_share_percent: self.options.max_tenant_share_percent,
            running: self.lock_running().clone(),
        };
        queue.claim_fairly(owner, max, now, *lease, shares).await
    }

    fn start(self: &Arc<Self>, group: Vec<ClaimedDelivery>) {
        let Some(tenant_id) = group.first().map(|delivery| delivery.tenant_id) else {
            return;
        };
        let pending = PendingGroup::of(self, tenant_id);
        let abort = self.lock_abort().signal();
        tokio::spawn(async move {
            tokio::select! {
                () = pending.engine.processor.process(&group, &abort) => {}
                never = pending.engine.keep_leased(&group) => match never {},
            }
        });
    }

    async fn keep_leased(&self, group: &[ClaimedDelivery]) -> Infallible {
        let DeliveryOptions { owner, lease, .. } = &self.options;
        let ids: Vec<_> = group.iter().map(|delivery| delivery.delivery_id).collect();
        loop {
            tokio::time::sleep(*lease / RENEWALS_PER_LEASE).await;
            let until = self.services.clock.now() + *lease;
            if let Err(error) = self.services.storage.queue.extend_leases(&ids, owner, until).await {
                let message = "could not extend the leases of a delivery that is still running";
                self.services.log(LogLevel::Warning, message, Some(&error));
            }
        }
    }

    async fn until_no_group_is_pending(&self) {
        let mut pending_groups = self.pending_groups.subscribe();
        let _ = pending_groups.wait_for(|groups| *groups == 0).await;
    }

    fn lock_running(&self) -> MutexGuard<'_, HashMap<Uuid, usize>> {
        self.running_by_tenant.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lock_abort(&self) -> MutexGuard<'_, AbortSwitch> {
        self.abort.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn by_message_and_domain(claimed: Vec<ClaimedDelivery>) -> impl Iterator<Item = Vec<ClaimedDelivery>> {
    let mut groups = BTreeMap::<(Uuid, String), Vec<ClaimedDelivery>>::new();
    for delivery in claimed {
        let group = (delivery.message_id, delivery.recipient_domain.to_ascii_lowercase());
        groups.entry(group).or_default().push(delivery);
    }

    groups.into_values()
}
