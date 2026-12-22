use std::sync::Arc;

use eggmail_core::log::{LogLevel, MtaLog};
use tokio::sync::Mutex;

use super::acme::renewal::CertificateRenewal;

const LOG_SOURCE: &str = "acme";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderStart {
    Started,
    AlreadyRunning,
    NotConfigured,
}

pub struct CertificateOrders {
    renewal: Option<Arc<CertificateRenewal>>,
    log: Arc<dyn MtaLog>,
    running: Arc<Mutex<()>>,
}

impl CertificateOrders {
    pub fn new(renewal: Option<Arc<CertificateRenewal>>, log: Arc<dyn MtaLog>) -> Self {
        Self { renewal, log, running: Arc::default() }
    }

    pub fn start(&self, names: Vec<String>) -> OrderStart {
        let Some(renewal) = self.renewal.clone() else {
            return OrderStart::NotConfigured;
        };
        let Ok(turn) = Arc::clone(&self.running).try_lock_owned() else {
            return OrderStart::AlreadyRunning;
        };
        let log = Arc::clone(&self.log);
        tokio::spawn(async move {
            if let Err(error) = renewal.request(&names).await {
                let message = format!("ACME request for {} failed", names.join(", "));
                log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
            }

            drop(turn);
        });
        OrderStart::Started
    }
}
