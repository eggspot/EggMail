use std::error::Error;
use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};

use eggmail_core::timestamps::iso_milliseconds;
use eggmail_core::{Clock, LogLevel, MtaLog};
use serde::Serialize;

pub(crate) const CATEGORY_PREFIX: &str = "Mta.";

pub struct ConsoleLog {
    minimum: LogLevel,
    clock: Arc<dyn Clock>,
    output: Mutex<Box<dyn Write + Send>>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct Line<'a> {
    timestamp: String,
    log_level: &'static str,
    category: String,
    message: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    exception: Option<String>,
}

impl ConsoleLog {
    pub fn to_standard_output(minimum: LogLevel, clock: Arc<dyn Clock>) -> Self {
        Self::new(minimum, clock, Box::new(std::io::stdout()))
    }

    pub fn new(minimum: LogLevel, clock: Arc<dyn Clock>, output: Box<dyn Write + Send>) -> Self {
        Self { minimum, clock, output: Mutex::new(output) }
    }
}

impl MtaLog for ConsoleLog {
    fn is_enabled(&self, level: LogLevel) -> bool {
        level >= self.minimum
    }

    fn write(&self, level: LogLevel, source: &str, message: &str, error: Option<&(dyn Error + 'static)>) {
        if !self.is_enabled(level) {
            return;
        }

        let line = Line {
            timestamp: iso_milliseconds(self.clock.now()),
            log_level: level_name(level),
            category: format!("{CATEGORY_PREFIX}{source}"),
            message,
            exception: error.map(with_causes),
        };
        let mut encoded = serde_json::to_vec(&line).expect("texts always fit in JSON");
        encoded.push(b'\n');
        let mut output = self.output.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = output.write_all(&encoded).and_then(|()| output.flush());
    }
}

pub(crate) fn level_name(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Trace => "Trace",
        LogLevel::Debug => "Debug",
        LogLevel::Information => "Information",
        LogLevel::Warning => "Warning",
        LogLevel::Error => "Error",
    }
}

pub(crate) fn with_causes(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        let detail = error.to_string();
        if !text.contains(&detail) {
            text.push_str(": ");
            text.push_str(&detail);
        }

        cause = error.source();
    }

    text
}
