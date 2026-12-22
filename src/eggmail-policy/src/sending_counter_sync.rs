use std::sync::Arc;

use eggmail_core::Clock;
use eggmail_storage::Result;
use eggmail_storage::records::SendingCounter;
use eggmail_storage::stores::config::ConfigStore;
use tokio::sync::Mutex;

use crate::sending_limits::{SendingLimits, Windows};

pub struct SendingCounterSync {
    limits: Arc<SendingLimits>,
    clock: Arc<dyn Clock>,
    pruned_hour: Mutex<Option<i64>>,
}

impl SendingCounterSync {
    pub fn new(limits: Arc<SendingLimits>, clock: Arc<dyn Clock>) -> Self {
        Self { limits, clock, pruned_hour: Mutex::default() }
    }

    pub async fn load(&self, config: &ConfigStore) -> Result<()> {
        let _only_one_at_a_time = self.pruned_hour.lock().await;
        self.absorb_stored(config).await
    }

    pub async fn flush(&self, config: &ConfigStore) -> Result<usize> {
        let mut pruned_hour = self.pruned_hour.lock().await;
        let current = Windows::at(self.clock.now());
        let changes = self.limits.take_changes();
        if !changes.is_empty() || *pruned_hour != Some(current.hour) {
            let unsaved = UnsavedChanges { limits: &self.limits, changes: &changes, is_saved: false };
            config.add_sending_counters(&changes, current.hour - 1, current.day - 1).await?;
            unsaved.mark_saved();
            *pruned_hour = Some(current.hour);
        }

        self.absorb_stored(config).await?;
        Ok(changes.len())
    }

    async fn absorb_stored(&self, config: &ConfigStore) -> Result<()> {
        let current = Windows::at(self.clock.now());
        let stored = config.sending_counters(current.hour, current.day).await?;
        self.limits.absorb_stored(&stored);
        Ok(())
    }
}

struct UnsavedChanges<'a> {
    limits: &'a SendingLimits,
    changes: &'a [SendingCounter],
    is_saved: bool,
}

impl UnsavedChanges<'_> {
    fn mark_saved(mut self) {
        self.is_saved = true;
    }
}

impl Drop for UnsavedChanges<'_> {
    fn drop(&mut self) {
        if !self.is_saved {
            self.limits.give_back_changes(self.changes);
        }
    }
}
