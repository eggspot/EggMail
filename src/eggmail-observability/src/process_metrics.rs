use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eggmail_core::metrics::Description;

use crate::metric_catalog::{ObservedMetric, labeled, single};

const CLOCK_TICKS_PER_SECOND: f64 = 100.0;
const USER_TICKS_FIELD: usize = 11;
const SYSTEM_TICKS_FIELD: usize = 12;

const OPEN_FILE_DESCRIPTORS: Description = Description {
    name: "mta.process.open_fds",
    unit: "{descriptor}",
    help: "Open file descriptors of the server process (Linux)",
    labels: &[],
};
const THREADS: Description = Description {
    name: "mta.process.threads",
    unit: "{thread}",
    help: "Operating-system threads of the server process (Linux)",
    labels: &[],
};
const RESIDENT_MEMORY: Description = Description {
    name: "mta.process.memory.resident",
    unit: "By",
    help: "Physical memory the server process uses (Linux)",
    labels: &[],
};
const CPU_TIME: Description = Description {
    name: "mta.process.cpu.time",
    unit: "s",
    help: "Processor time the server process has used, by mode (user, system) (Linux)",
    labels: &["mode"],
};

pub fn of_this_process() -> [ObservedMetric; 4] {
    of_process_in(Path::new("/proc/self"))
}

pub fn of_process_in(directory: &Path) -> [ObservedMetric; 4] {
    let process = Arc::new(ProcessDirectory(directory.to_owned()));
    let observed = |read: fn(&ProcessDirectory) -> Option<u64>| {
        let process = Arc::clone(&process);
        move || read(&process).map(single).unwrap_or_default()
    };
    let cpu_time = {
        let process = Arc::clone(&process);
        move || {
            let Some((user, system)) = process.cpu_seconds() else {
                return Vec::new();
            };
            vec![labeled("user", user), labeled("system", system)]
        }
    };
    [
        ObservedMetric::gauge(OPEN_FILE_DESCRIPTORS, observed(ProcessDirectory::open_file_descriptors)),
        ObservedMetric::gauge(THREADS, observed(ProcessDirectory::threads)),
        ObservedMetric::gauge(RESIDENT_MEMORY, observed(ProcessDirectory::resident_bytes)),
        ObservedMetric::counter(CPU_TIME, cpu_time),
    ]
}

pub struct ProcessDirectory(PathBuf);

impl ProcessDirectory {
    pub fn of_process(id: u32) -> Self {
        Self(Path::new("/proc").join(id.to_string()))
    }

    fn open_file_descriptors(&self) -> Option<u64> {
        let entries = fs::read_dir(self.0.join("fd")).ok()?.count() as u64;
        Some(entries.saturating_sub(1))
    }

    fn threads(&self) -> Option<u64> {
        self.status("Threads:")
    }

    fn resident_bytes(&self) -> Option<u64> {
        self.status("VmRSS:").map(|kibibytes| kibibytes * 1024)
    }

    fn status(&self, name: &str) -> Option<u64> {
        let status = fs::read_to_string(self.0.join("status")).ok()?;
        let value = status.lines().find_map(|line| line.strip_prefix(name))?;
        value.split_whitespace().next()?.parse().ok()
    }

    pub fn cpu_seconds(&self) -> Option<(f64, f64)> {
        let stat = fs::read_to_string(self.0.join("stat")).ok()?;
        let (_, after_name) = stat.rsplit_once(')')?;
        let seconds = |field: usize| {
            let ticks: u64 = after_name.split_whitespace().nth(field)?.parse().ok()?;
            Some(ticks as f64 / CLOCK_TICKS_PER_SECOND)
        };
        Some((seconds(USER_TICKS_FIELD)?, seconds(SYSTEM_TICKS_FIELD)?))
    }
}
