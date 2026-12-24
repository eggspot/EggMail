mod acknowledgements;
mod client;
mod message;
pub mod options;
mod pace;
mod report;
mod statistics;
mod tally;
mod worker;

use std::sync::Arc;
use std::time::Duration;

use eggmail_core::AbortSignal;
use tokio::task::JoinSet;
use tokio::time::{Instant, interval};

use crate::Result;
use crate::load::acknowledgements::Acknowledgements;
use crate::load::options::{Amount, LoadOptions};
use crate::load::statistics::StatisticsFile;
use crate::load::tally::Tally;
use crate::load::worker::{Turns, Worker};
use crate::machine::cpu_time_of;

pub use report::{LatencyMilliseconds, LoadReport};

const BETWEEN_PROGRESS_LINES: Duration = Duration::from_secs(1);

pub(crate) struct Run {
    pub(crate) options: LoadOptions,
    pub(crate) tally: Tally,
    pub(crate) turns: Turns,
    pub(crate) acknowledgements: Acknowledgements,
    pub(crate) started: Instant,
}

pub async fn run(options: LoadOptions, stop: AbortSignal) -> Result<LoadReport> {
    options.check()?;
    println!("load: {options}");
    let acknowledgements = Acknowledgements::open(options.ack_log.as_deref())?;
    let statistics = options.statistics.as_ref().map(StatisticsFile::open).transpose()?;
    let server_cpu = || options.server_process.and_then(cpu_time_of);
    let server_cpu_before = server_cpu();
    if options.server_process.is_some() && server_cpu_before.is_none() {
        eprintln!("the CPU time of the server process cannot be read here; it is left out");
    }

    let run = Arc::new(Run {
        turns: Turns::new(options.amount, options.first_sequence),
        tally: Tally::default(),
        acknowledgements,
        started: Instant::now(),
        options: options.clone(),
    });
    let mut workers = JoinSet::new();
    for index in 0..options.connections {
        let worker = Worker::new(index, Arc::clone(&run))?;
        let stop = stop.clone();
        workers.spawn(async move { stop.unless_requested(worker.run()).await });
    }

    let progress = tokio::spawn(show_progress(Arc::clone(&run)));
    let recorder = statistics.map(|file| tokio::spawn(file.record_regularly(Arc::clone(&run))));
    while let Some(ended) = workers.join_next().await {
        ended?;
    }

    let elapsed = run.started.elapsed();
    progress.abort();
    if let Some(recorder) = recorder {
        recorder.abort();
        let _ = recorder.await;
        StatisticsFile::open(options.statistics.as_ref().expect("the file of the recorder"))?.record(&run, true)?;
    }

    run.acknowledgements.flush()?;
    let server_cpu = server_cpu().zip(server_cpu_before).map(|(after, before)| after.saturating_sub(before));
    Ok(LoadReport::of(&run, elapsed, server_cpu))
}

async fn show_progress(run: Arc<Run>) {
    let mut ticks = interval(BETWEEN_PROGRESS_LINES);
    ticks.tick().await;
    let mut before = 0;
    loop {
        ticks.tick().await;
        let accepted = run.tally.accepted();
        let seconds = run.started.elapsed().as_secs_f64();
        println!("  {seconds:6.1}s accepted={accepted} rate={}/s", accepted - before);
        before = accepted;
    }
}

impl Run {
    pub(crate) fn deadline(&self) -> Option<Instant> {
        match self.options.amount {
            Amount::Messages(_) => None,
            Amount::Duration(duration) => Some(self.started + duration),
        }
    }
}
