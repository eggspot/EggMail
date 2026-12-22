use std::error::Error;
use std::sync::Arc;

use eggmail_core::{LogLevel, MtaLog};

pub struct LogFanOut {
    logs: Vec<Arc<dyn MtaLog>>,
}

impl LogFanOut {
    pub fn new(logs: Vec<Arc<dyn MtaLog>>) -> Self {
        Self { logs }
    }
}

impl MtaLog for LogFanOut {
    fn is_enabled(&self, level: LogLevel) -> bool {
        self.logs.iter().any(|log| log.is_enabled(level))
    }

    fn write(&self, level: LogLevel, source: &str, message: &str, error: Option<&(dyn Error + 'static)>) {
        for log in self.logs.iter().filter(|log| log.is_enabled(level)) {
            log.write(level, source, message, error);
        }
    }
}
