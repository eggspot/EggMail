use std::time::Duration;

use super::activity::WriterActivity;
use crate::options::SqliteOptions;

pub(crate) const MIN_COMMIT_SAMPLES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SqlitePressure {
    pub waiting_commands: usize,
    pub queue_deep_for: Duration,
    pub commit_p99: Duration,
    pub commit_samples: usize,
    pub is_advisory: bool,
}

pub(crate) fn measure<'a>(
    writers: impl IntoIterator<Item = (usize, &'a WriterActivity)>,
    options: &SqliteOptions,
    now: Duration,
) -> SqlitePressure {
    let mut pressure = SqlitePressure::default();
    let since = now.saturating_sub(options.pressure_window);
    for (waiting, activity) in writers {
        pressure.waiting_commands = pressure.waiting_commands.max(waiting);
        if let Some(deep_since) = activity.deep_since().filter(|_| waiting >= options.pressure_queue_depth) {
            pressure.queue_deep_for = pressure.queue_deep_for.max(now.saturating_sub(deep_since));
            pressure.is_advisory |= pressure.queue_deep_for >= options.pressure_queue_duration;
        }

        let commits = activity.commits_since(since);
        if commits.len() >= MIN_COMMIT_SAMPLES {
            let samples = commits.len();
            let p99 = percentile_99(commits);
            if p99 > pressure.commit_p99 {
                pressure.commit_p99 = p99;
                pressure.commit_samples = samples;
            }
        }
    }

    pressure.is_advisory |= pressure.commit_p99 > options.pressure_commit_p99;
    pressure
}

fn percentile_99(mut samples: Vec<Duration>) -> Duration {
    samples.sort_unstable();
    let rank = (samples.len() * 99).div_ceil(100).max(1);
    samples.get(rank - 1).copied().unwrap_or_default()
}

#[cfg(test)]
mod tests;
