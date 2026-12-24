use std::collections::HashMap;
use std::future::pending;

use eggmail_core::{AbortSignal, AbortSwitch};
use tokio::task::{Id, JoinSet};

#[derive(Default)]
pub(super) struct Background {
    stopping: AbortSwitch,
    tasks: JoinSet<()>,
    names: HashMap<Id, &'static str>,
}

impl Background {
    pub(super) fn start(&mut self, name: &'static str, work: impl Future<Output = ()> + Send + 'static) {
        self.start_until_stopped(name, |stop| async move {
            stop.unless_requested(work).await;
        });
    }

    pub(super) fn start_until_stopped<W>(&mut self, name: &'static str, work: impl FnOnce(AbortSignal) -> W)
    where
        W: Future<Output = ()> + Send + 'static,
    {
        let task = self.tasks.spawn(work(self.stopping.signal()));
        self.names.insert(task.id(), name);
    }

    pub(super) async fn unexpected_end(&mut self) -> String {
        let (id, reason) = match self.tasks.join_next_with_id().await {
            Some(Ok((id, ()))) => (id, "it ended without being asked to".to_owned()),
            Some(Err(error)) => (error.id(), error.to_string()),
            None => pending().await,
        };
        let name = self.names.get(&id).copied().unwrap_or("unknown");
        format!("the background service '{name}' stopped: {reason}")
    }

    pub(super) async fn stop(mut self) {
        self.stopping.abort();
        while self.tasks.join_next().await.is_some() {}
    }
}
