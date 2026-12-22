use std::error::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    Trace,
    Debug,
    Information,
    Warning,
    Error,
}

pub trait MtaLog: Send + Sync {
    fn is_enabled(&self, level: LogLevel) -> bool;

    fn write(&self, level: LogLevel, source: &str, message: &str, error: Option<&(dyn Error + 'static)>);
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NullLog;

impl MtaLog for NullLog {
    fn is_enabled(&self, _level: LogLevel) -> bool {
        false
    }

    fn write(&self, _level: LogLevel, _source: &str, _message: &str, _error: Option<&(dyn Error + 'static)>) {}
}
