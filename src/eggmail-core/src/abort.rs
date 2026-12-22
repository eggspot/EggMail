use std::future::{Future, pending};

use tokio::sync::watch;

#[derive(Debug, Default)]
pub struct AbortSwitch {
    requested: watch::Sender<bool>,
}

impl AbortSwitch {
    pub fn signal(&self) -> AbortSignal {
        AbortSignal { requested: self.requested.subscribe() }
    }

    pub fn abort(&self) {
        self.requested.send_replace(true);
    }
}

#[derive(Debug, Clone)]
pub struct AbortSignal {
    requested: watch::Receiver<bool>,
}

impl AbortSignal {
    pub fn is_requested(&self) -> bool {
        *self.requested.borrow()
    }

    pub async fn requested(&self) {
        let mut requested = self.requested.clone();
        let is_switch_gone = requested.wait_for(|requested| *requested).await.is_err();
        if is_switch_gone {
            pending::<()>().await;
        }
    }

    pub async fn unless_requested<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            result = work => Some(result),
            () = self.requested() => None,
        }
    }
}
