use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::StorageError;
use eggmail_storage::records::MailboxUsage;
use eggmail_storage::stores::mail::MailStore;
use tokio::sync::watch;
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

const LOG_SOURCE: &str = "mailboxes";
const BETWEEN_LOOKS: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, Default)]
struct Watched {
    watchers: usize,
    sequence: i64,
}

#[derive(Debug, Clone, Copy, Default)]
struct Round {
    number: u64,
    is_last: bool,
}

pub struct MailWatch {
    store: MailStore,
    log: Arc<dyn MtaLog>,
    watched: Mutex<HashMap<Uuid, Watched>>,
    rounds: watch::Sender<Round>,
}

struct LastRound<'w>(&'w MailWatch);

impl Drop for LastRound<'_> {
    fn drop(&mut self) {
        self.0.rounds.send_modify(|round| round.is_last = true);
    }
}

impl MailWatch {
    pub fn new(store: MailStore, log: Arc<dyn MtaLog>) -> Self {
        Self { store, log, watched: Mutex::default(), rounds: watch::Sender::default() }
    }

    pub async fn subscribe(self: &Arc<Self>, mailbox_ids: &[Uuid]) -> Result<MailSubscription, StorageError> {
        let mut subscription = MailSubscription {
            watch: Arc::clone(self),
            rounds: self.rounds.subscribe(),
            seen: mailbox_ids.iter().map(|id| (*id, 0)).collect(),
        };
        self.count_watcher(&subscription);
        let usage = self.store.usage(mailbox_ids).await?;
        self.note(&usage);
        subscription.seen.extend(usage.iter().map(|usage| (usage.mailbox_id, usage.change_sequence)));
        Ok(subscription)
    }

    fn count_watcher(&self, subscription: &MailSubscription) {
        let mut watched = self.watched();
        for id in subscription.seen.keys() {
            watched.entry(*id).or_default().watchers += 1;
        }
    }

    pub async fn run(&self) {
        let _last_round = LastRound(self);
        let mut ticks = interval(BETWEEN_LOOKS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut is_failing = false;
        loop {
            ticks.tick().await;
            let looked = self.look().await;
            if let Err(error) = &looked
                && !is_failing
            {
                let message = "the mailboxes people have open could not be checked for new mail";
                self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(error));
            }

            is_failing = looked.is_err();
        }
    }

    pub async fn look(&self) -> Result<(), StorageError> {
        let ids: Vec<Uuid> = self.watched().keys().copied().collect();
        if ids.is_empty() {
            return Ok(());
        }

        self.note(&self.store.usage(&ids).await?);
        Ok(())
    }

    fn note(&self, usage: &[MailboxUsage]) {
        let mut has_changed = false;
        let mut watched = self.watched();
        for usage in usage {
            if let Some(watched) = watched.get_mut(&usage.mailbox_id)
                && usage.change_sequence > watched.sequence
            {
                watched.sequence = usage.change_sequence;
                has_changed = true;
            }
        }

        drop(watched);
        if has_changed {
            self.rounds.send_modify(|round| round.number += 1);
        }
    }

    fn watched(&self) -> MutexGuard<'_, HashMap<Uuid, Watched>> {
        self.watched.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct MailSubscription {
    watch: Arc<MailWatch>,
    rounds: watch::Receiver<Round>,
    seen: HashMap<Uuid, i64>,
}

impl MailSubscription {
    pub fn sequences(&self) -> Vec<(Uuid, i64)> {
        let mut sequences: Vec<_> = self.seen.iter().map(|(id, sequence)| (*id, *sequence)).collect();
        sequences.sort_unstable();
        sequences
    }

    pub async fn changed(&mut self) -> Option<Vec<(Uuid, i64)>> {
        loop {
            if self.rounds.borrow_and_update().is_last {
                return None;
            }

            let changed = self.take_changes();
            if !changed.is_empty() {
                return Some(changed);
            }

            self.rounds.changed().await.ok()?;
        }
    }

    fn take_changes(&mut self) -> Vec<(Uuid, i64)> {
        let watched = self.watch.watched();
        let mut changed = Vec::new();
        for (id, seen) in &mut self.seen {
            let latest = watched.get(id).map_or(0, |watched| watched.sequence);
            if latest > *seen {
                *seen = latest;
                changed.push((*id, latest));
            }
        }

        changed.sort_unstable();
        changed
    }
}

impl Drop for MailSubscription {
    fn drop(&mut self) {
        let mut watched = self.watch.watched();
        for id in self.seen.keys() {
            let Some(entry) = watched.get_mut(id) else {
                continue;
            };
            entry.watchers -= 1;
            if entry.watchers == 0 {
                watched.remove(id);
            }
        }
    }
}
