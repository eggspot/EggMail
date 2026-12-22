use std::future::{Future, pending};

use tokio::sync::watch;

pub(crate) struct AbortSwitch {
    requested: watch::Sender<bool>,
}

impl AbortSwitch {
    pub(crate) fn new() -> Self {
        Self { requested: watch::Sender::new(false) }
    }

    pub(crate) fn signal(&self) -> AbortSignal {
        AbortSignal { requested: self.requested.subscribe() }
    }

    pub(crate) fn abort(&self) {
        self.requested.send_replace(true);
    }
}

#[derive(Clone)]
pub(crate) struct AbortSignal {
    requested: watch::Receiver<bool>,
}

impl AbortSignal {
    pub(crate) fn is_requested(&self) -> bool {
        *self.requested.borrow()
    }

    pub(crate) async fn requested(&self) {
        let mut requested = self.requested.clone();
        let is_switch_gone = requested.wait_for(|requested| *requested).await.is_err();
        if is_switch_gone {
            pending::<()>().await;
        }
    }

    pub(crate) async fn unless_requested<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            result = work => Some(result),
            () = self.requested() => None,
        }
    }
}
