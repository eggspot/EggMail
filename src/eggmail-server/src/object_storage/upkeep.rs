use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::futures::{BoxFuture, join_all};
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::Storage;
use eggmail_storage::records::{BodyKind, BodyToMove, Lease, ObjectDeletion};
use tokio::sync::Mutex;
use tokio::time::{MissedTickBehavior, interval};

use super::{LOG_SOURCE, ObjectStorage, metrics};
use crate::error::Result;

const BETWEEN_LOOKS: Duration = Duration::from_secs(5);
const LEASE_NAME: &str = "object-storage";
const LEASE: Duration = Duration::from_mins(2);
const BODIES_AT_ONCE: usize = 8;
const DELETIONS_AT_ONCE: usize = 32;
const FIRST_PAUSE_OF_A_DELETION: Duration = Duration::from_mins(5);
const MAX_DOUBLINGS: u32 = 8;
const FIRST_SWEEP: Duration = Duration::from_hours(1);
const BETWEEN_SWEEPS: Duration = Duration::from_hours(24);
const AGE_OF_A_LEFTOVER: Duration = Duration::from_hours(48);

#[derive(Default)]
struct SweepPlace {
    kind_index: usize,
    next: Option<String>,
}

struct Progress {
    lease: Option<Lease>,
    next_sweep_at: Duration,
    sweep: Option<SweepPlace>,
}

pub struct ObjectUpkeep {
    objects: Arc<ObjectStorage>,
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    owner: String,
    progress: Mutex<Progress>,
}

impl ObjectUpkeep {
    pub fn new(
        objects: Arc<ObjectStorage>,
        storage: Arc<Storage>,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Self {
        let next_sweep_at = clock.monotonic() + FIRST_SWEEP;
        let progress = Mutex::new(Progress { lease: None, next_sweep_at, sweep: None });
        Self { objects, storage, clock, log, owner: ids::compact(ids::new_id()), progress }
    }

    pub async fn run(&self) {
        let mut ticks = interval(BETWEEN_LOOKS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            while self.run_once().await {}
        }
    }

    pub async fn run_once(&self) -> bool {
        let mut progress = self.progress.lock().await;
        self.objects.check_when_due().await;
        if !self.objects.takes_objects() {
            return false;
        }

        match self.work(&mut progress).await {
            Ok(has_more) => has_more && self.objects.takes_objects(),
            Err(error) => {
                self.log.write(LogLevel::Warning, LOG_SOURCE, "moving message bodies failed", Some(&error));
                false
            }
        }
    }

    async fn work(&self, progress: &mut Progress) -> Result<bool> {
        if !self.is_in_charge(&mut progress.lease).await? {
            return Ok(false);
        }

        self.objects.replace_key_when_old().await?;
        let mut has_more = false;
        for kind in self.storage.bodies.kinds() {
            has_more |= self.move_bodies(kind).await?;
        }

        has_more |= self.delete_due_objects().await?;
        has_more |= self.sweep_one_page(progress).await?;
        Ok(has_more)
    }

    async fn is_in_charge(&self, lease: &mut Option<Lease>) -> Result<bool> {
        let now = self.clock.now();
        let is_fresh = lease.as_ref().is_some_and(|lease| now + LEASE / 2 < lease.lease_until);
        if !is_fresh {
            *lease = self.storage.config.acquire_lease(LEASE_NAME, &self.owner, LEASE, now).await?;
        }

        Ok(lease.is_some())
    }

    async fn move_bodies(&self, kind: BodyKind) -> Result<bool> {
        let bodies = self.storage.bodies.bodies_to_move(kind, BODIES_AT_ONCE).await?;
        let is_full = bodies.len() == BODIES_AT_ONCE;
        let moves = bodies.into_iter().map(|body| Box::pin(self.move_body(body)) as BoxFuture<'_, Result<()>>);
        for result in join_all(moves).await {
            result?;
        }

        Ok(is_full)
    }

    async fn move_body(&self, body: BodyToMove) -> Result<()> {
        let kind = body.reference.kind();
        let Ok(object_key) = self.objects.store(kind, body.tenant_id, &body.raw).await else {
            return Ok(());
        };
        if self.storage.bodies.complete_move(body.reference, &object_key).await? {
            metrics::MOVED.add_for(&[kind.name()], 1);
        } else {
            let _ = self.objects.delete(&object_key).await;
        }

        Ok(())
    }

    async fn delete_due_objects(&self) -> Result<bool> {
        let due = self.storage.bodies.deletions_due(self.clock.now(), DELETIONS_AT_ONCE).await?;
        let is_full = due.len() == DELETIONS_AT_ONCE;
        let deletions = due.iter().map(|deletion| Box::pin(self.delete_object(deletion)) as BoxFuture<'_, Result<()>>);
        for result in join_all(deletions).await {
            result?;
        }

        Ok(is_full)
    }

    async fn delete_object(&self, deletion: &ObjectDeletion) -> Result<()> {
        if self.objects.delete(&deletion.object_key).await.is_ok() {
            metrics::DELETED.add(1);
            return Ok(self.storage.bodies.finish_deletion(deletion).await?);
        }

        let doublings = u32::try_from(deletion.attempts).unwrap_or(0).min(MAX_DOUBLINGS);
        let until = self.clock.now() + FIRST_PAUSE_OF_A_DELETION * 2_u32.pow(doublings);
        Ok(self.storage.bodies.postpone_deletion(deletion, until).await?)
    }

    async fn sweep_one_page(&self, progress: &mut Progress) -> Result<bool> {
        let place = match progress.sweep.take() {
            Some(place) => place,
            None if self.clock.monotonic() >= progress.next_sweep_at => SweepPlace::default(),
            None => return Ok(false),
        };
        progress.next_sweep_at = self.clock.monotonic() + BETWEEN_SWEEPS;
        let Some(kind) = self.storage.bodies.kinds().get(place.kind_index).copied() else {
            return Ok(false);
        };
        let page = match self.objects.list(kind, place.next.as_deref()).await {
            Ok(page) => page,
            Err(error) => {
                progress.next_sweep_at = self.clock.monotonic() + FIRST_SWEEP;
                let message = "looking for objects that nothing uses failed";
                self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                return Ok(false);
            }
        };
        let now = self.clock.now();
        let old = page.objects.into_iter().filter(|object| object.modified_at + AGE_OF_A_LEFTOVER <= now);
        let old: Vec<_> = old.map(|object| object.key).collect();
        let leftovers = self.storage.bodies.unknown_objects(kind, &old).await?;
        if !leftovers.is_empty() {
            let delay = Duration::from_hours(24) * self.storage.options().mail.object_delete_delay_days;
            self.storage.bodies.delete_later(kind, &leftovers, now + delay).await?;
            let message = format!("{} {} object(s) that nothing uses will be deleted", leftovers.len(), kind.name());
            self.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        }

        let is_last_page = page.next.is_none();
        let kind_index = place.kind_index + usize::from(is_last_page);
        progress.sweep = Some(SweepPlace { kind_index, next: page.next });
        Ok(true)
    }
}
