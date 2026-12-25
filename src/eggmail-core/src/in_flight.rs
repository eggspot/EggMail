use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;

use crate::futures::BoxFuture;

type Pending<K, V> = Mutex<HashMap<K, watch::Receiver<Option<V>>>>;

#[derive(Clone)]
pub struct InFlight<K, V> {
    pending: Arc<Pending<K, V>>,
}

impl<K, V> Default for InFlight<K, V> {
    fn default() -> Self {
        Self { pending: Arc::default() }
    }
}

impl<K, V> InFlight<K, V>
where
    K: Clone + Eq + Hash + Send + 'static,
    V: Clone + Send + Sync + 'static,
{
    pub async fn join_or_start(
        &self,
        key: K,
        work: impl FnOnce() -> BoxFuture<'static, V> + Send + 'static,
    ) -> Option<V> {
        let mut outcome = self.pending_or_started(key, work);
        outcome.wait_for(Option::is_some).await.ok()?.clone()
    }

    fn pending_or_started(
        &self,
        key: K,
        work: impl FnOnce() -> BoxFuture<'static, V> + Send + 'static,
    ) -> watch::Receiver<Option<V>> {
        let mut pending = lock(&self.pending);
        if let Some(outcome) = pending.get(&key) {
            return outcome.clone();
        }

        let (sender, receiver) = watch::channel(None);
        pending.insert(key.clone(), receiver.clone());
        drop(pending);
        let entry = PendingEntry { pending: Arc::clone(&self.pending), key };
        tokio::spawn(async move {
            let value = work().await;
            drop(entry);
            sender.send_replace(Some(value));
        });
        receiver
    }
}

struct PendingEntry<K: Eq + Hash, V> {
    pending: Arc<Pending<K, V>>,
    key: K,
}

impl<K: Eq + Hash, V> Drop for PendingEntry<K, V> {
    fn drop(&mut self) {
        lock(&self.pending).remove(&self.key);
    }
}

fn lock<K, V>(pending: &Pending<K, V>) -> MutexGuard<'_, HashMap<K, watch::Receiver<Option<V>>>> {
    pending.lock().unwrap_or_else(PoisonError::into_inner)
}
