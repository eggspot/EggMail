use std::error::Error;
use std::time::Duration;

use eggmail_core::BoxFuture;

pub trait SwitchHost: Send + Sync {
    fn stop_accepting(&self);

    fn resume_accepting(&self);

    fn pause_dispatch(&self);

    fn resume_dispatch(&self);

    fn finish_deliveries(&self, timeout: Duration) -> BoxFuture<'_, Result<(), Box<dyn Error + Send + Sync>>>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct OfflineHost;

impl SwitchHost for OfflineHost {
    fn stop_accepting(&self) {}

    fn resume_accepting(&self) {}

    fn pause_dispatch(&self) {}

    fn resume_dispatch(&self) {}

    fn finish_deliveries(&self, _timeout: Duration) -> BoxFuture<'_, Result<(), Box<dyn Error + Send + Sync>>> {
        Box::pin(async { Ok(()) })
    }
}
