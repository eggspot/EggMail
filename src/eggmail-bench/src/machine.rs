use std::env::consts::{ARCH, OS};
use std::time::Duration;

use eggmail_observability::process_metrics::ProcessDirectory;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Machine {
    pub processor_count: usize,
    #[serde(rename = "OS")]
    pub os: String,
    pub runtime: String,
}

impl Machine {
    pub(crate) fn this() -> Self {
        let build = if cfg!(debug_assertions) { "a debug build, not for numbers" } else { "release build" };
        Self {
            processor_count: std::thread::available_parallelism().map_or(1, usize::from),
            os: format!("{OS} {ARCH}"),
            runtime: format!("EggMail {} ({build})", eggmail_core::VERSION),
        }
    }
}

pub(crate) fn cpu_time_of(process: u32) -> Option<Duration> {
    let (user, system) = ProcessDirectory::of_process(process).cpu_seconds()?;
    Some(Duration::from_secs_f64(user + system))
}

pub(crate) fn cpu_milliseconds_per_thousand(used: Option<Duration>, messages: u64) -> Option<f64> {
    let used = used.filter(|_| messages > 0)?;
    Some(rounded(used.as_secs_f64() * 1e6 / messages as f64, 1))
}

pub(crate) fn rounded(value: f64, digits: i32) -> f64 {
    let scale = 10_f64.powi(digits);
    (value * scale).round() / scale
}
