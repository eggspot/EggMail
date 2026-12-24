use tokio::sync::watch;

#[derive(Debug, Default)]
pub struct ChangeSignal(watch::Sender<u64>);

impl ChangeSignal {
    pub fn note(&self) {
        self.0.send_modify(|version| *version += 1);
    }

    pub fn version(&self) -> u64 {
        *self.0.borrow()
    }

    pub async fn changed_since(&self, version: u64) {
        let _ = self.0.subscribe().wait_for(|current| *current != version).await;
    }
}
