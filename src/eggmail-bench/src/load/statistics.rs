use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::time::sleep;

use crate::load::Run;
use crate::load::options::StatisticsOptions;
use crate::load::report::LatencyMilliseconds;
use crate::machine::rounded;

pub(crate) struct StatisticsFile {
    file: File,
    interval: Duration,
}

#[derive(Serialize)]
struct StatisticsLine {
    t: String,
    elapsed_s: f64,
    accepted: u64,
    rejected: u64,
    connect_errors: u64,
    session_limit_closes: u64,
    interval_accepted: usize,
    p50_ms: f64,
    p95_ms: f64,
    p99_ms: f64,
    max_ms: f64,
    #[serde(rename = "final")]
    is_final: bool,
}

impl StatisticsFile {
    pub(crate) fn open(options: &StatisticsOptions) -> io::Result<Self> {
        let file = OpenOptions::new().create(true).append(true).open(&options.file)?;
        Ok(Self { file, interval: options.interval })
    }

    pub(crate) async fn record_regularly(mut self, run: Arc<Run>) {
        loop {
            sleep(self.interval).await;
            if let Err(error) = self.record(&run, false) {
                eprintln!("the statistics file cannot be written: {error}");
            }
        }
    }

    pub(crate) fn record(&mut self, run: &Run, is_final: bool) -> io::Result<()> {
        let tally = &run.tally;
        let recent = tally.take_recent_latencies();
        let LatencyMilliseconds { p50, p95, p99, max } = LatencyMilliseconds::of(&recent);
        let line = StatisticsLine {
            t: OffsetDateTime::now_utc().format(&Rfc3339).map_err(io::Error::other)?,
            elapsed_s: rounded(run.started.elapsed().as_secs_f64(), 1),
            accepted: tally.accepted(),
            rejected: tally.rejected(),
            connect_errors: tally.connection_errors(),
            session_limit_closes: tally.session_limit_closes(),
            interval_accepted: recent.count(),
            p50_ms: p50,
            p95_ms: p95,
            p99_ms: p99,
            max_ms: max,
            is_final,
        };
        let mut text = serde_json::to_vec(&line)?;
        text.push(b'\n');
        self.file.write_all(&text)
    }
}
