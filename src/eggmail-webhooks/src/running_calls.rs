use std::collections::HashMap;

use tokio::task::{Id, JoinError, JoinSet};
use uuid::Uuid;

#[derive(Default)]
pub(crate) struct RunningCalls {
    tasks: JoinSet<()>,
    endpoints: HashMap<Id, Uuid>,
}

impl RunningCalls {
    pub(crate) fn count(&self) -> usize {
        self.endpoints.len()
    }

    pub(crate) fn count_to(&self, endpoint_id: Uuid) -> usize {
        self.endpoints.values().filter(|running| **running == endpoint_id).count()
    }

    pub(crate) fn endpoints_with(&self, count: usize) -> Vec<Uuid> {
        let mut endpoints: Vec<Uuid> = self.endpoints.values().copied().collect();
        endpoints.sort_unstable();
        endpoints.dedup();
        endpoints.retain(|endpoint_id| self.count_to(*endpoint_id) >= count);
        endpoints
    }

    pub(crate) fn start(&mut self, endpoint_id: Uuid, call: impl Future<Output = ()> + Send + 'static) {
        let id = self.tasks.spawn(call).id();
        self.endpoints.insert(id, endpoint_id);
    }

    pub(crate) async fn next_finished(&mut self) {
        if let Some(finished) = self.tasks.join_next_with_id().await {
            self.forget(finished);
        }
    }

    pub(crate) fn collect_finished(&mut self) {
        while let Some(finished) = self.tasks.try_join_next_with_id() {
            self.forget(finished);
        }
    }

    fn forget(&mut self, finished: Result<(Id, ()), JoinError>) {
        let id = finished.map_or_else(|error| error.id(), |(id, ())| id);
        self.endpoints.remove(&id);
    }
}
