mod load_process;
mod meter;
mod report;
mod server;

use std::env;
use std::env::consts::EXE_SUFFIX;
use std::path::{Path, PathBuf};

use eggmail_storage::options::{HistoryMode, SqliteSyncMode, StorageBackend};

use self::load_process::LoadProcess;
use self::meter::Meter;
use self::server::BenchServer;
use crate::Result;
use crate::arguments::{Arguments, InvalidArguments};
use crate::customer::Customer;
use crate::measure::HeapCounter;
use crate::sink::{Sink, SinkOptions};

pub use report::{Delivery, Ingest, PipelineReport};

pub const POSTGRES_VARIABLE: &str = "EGGMAIL_BENCH_POSTGRES";
const TOOLS_VARIABLE: &str = "EGGMAIL_BENCH_TOOLS";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Ingest,
    Delivery,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Traffic {
    pub messages: u64,
    pub connections: usize,
    pub size: usize,
    pub recipients: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipelineOptions {
    pub label: String,
    pub backend: StorageBackend,
    pub sync_mode: SqliteSyncMode,
    pub history: HistoryMode,
    pub retains_content: bool,
    pub phase: Phase,
    pub traffic: Traffic,
    pub offers_tls: bool,
    pub idle_connections: usize,
    pub load_generator: PathBuf,
}

impl Default for Traffic {
    fn default() -> Self {
        Self { messages: 50_000, connections: 32, size: 2048, recipients: 1 }
    }
}

impl Traffic {
    pub fn read(arguments: &mut Arguments) -> std::result::Result<Self, InvalidArguments> {
        let default = Self::default();
        Ok(Self {
            messages: arguments.value_or("messages", default.messages)?,
            connections: arguments.value_or("connections", default.connections)?,
            size: arguments.value_or("size", default.size)?,
            recipients: arguments.value_or("rcpt", default.recipients)?,
        })
    }
}

impl PipelineOptions {
    pub fn with_load_generator(load_generator: PathBuf) -> Self {
        Self {
            label: String::new(),
            backend: StorageBackend::Sqlite,
            sync_mode: SqliteSyncMode::Off,
            history: HistoryMode::Full,
            retains_content: true,
            phase: Phase::Both,
            traffic: Traffic::default(),
            offers_tls: true,
            idle_connections: 2,
            load_generator,
        }
    }

    pub fn read(arguments: &mut Arguments) -> Result<Self> {
        let default = Self::with_load_generator(load_generator()?);
        Ok(Self {
            label: arguments.text_or("label", "")?,
            backend: one_of(
                arguments,
                "backend",
                &[("sqlite", StorageBackend::Sqlite), ("postgres", StorageBackend::Postgres)],
            )?,
            sync_mode: one_of(
                arguments,
                "sync",
                &[("off", SqliteSyncMode::Off), ("normal", SqliteSyncMode::Normal), ("full", SqliteSyncMode::Full)],
            )?,
            history: one_of(
                arguments,
                "history",
                &[("full", HistoryMode::Full), ("statsonly", HistoryMode::StatsOnly)],
            )?,
            phase: one_of(
                arguments,
                "phase",
                &[("both", Phase::Both), ("ingest", Phase::Ingest), ("delivery", Phase::Delivery)],
            )?,
            retains_content: arguments.value_or("content", default.retains_content)?,
            traffic: Traffic::read(arguments)?,
            offers_tls: arguments.value_or("tls", default.offers_tls)?,
            idle_connections: arguments.value_or("idle", default.idle_connections)?,
            load_generator: default.load_generator,
        })
    }
}

fn one_of<T: Copy>(
    arguments: &mut Arguments,
    name: &str,
    choices: &[(&str, T)],
) -> std::result::Result<T, InvalidArguments> {
    let chosen = arguments.text_or(name, choices[0].0)?;
    let known: Vec<&str> = choices.iter().map(|(choice, _)| *choice).collect();
    let found = choices.iter().find(|(choice, _)| *choice == chosen);
    found
        .map(|(_, value)| *value)
        .ok_or_else(|| InvalidArguments::new(format!("--{name} cannot be '{chosen}', only {}", known.join(", "))))
}

pub fn load_generator() -> Result<PathBuf> {
    let path = match env::var_os(TOOLS_VARIABLE) {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()?.with_file_name(format!("mta-tools{EXE_SUFFIX}")),
    };
    if path.is_file() {
        return Ok(path);
    }

    Err(format!("{} is missing: build eggmail-bench, or name it with {TOOLS_VARIABLE}", path.display()).into())
}

pub async fn run(options: PipelineOptions, heap: HeapCounter) -> Result<PipelineReport> {
    let mut server = BenchServer::build(&options).await?;
    if options.phase == Phase::Both {
        server.start().await?;
    } else {
        server.start_without_delivery()?;
    }

    let load = LoadProcess {
        generator: &options.load_generator,
        port: server.port(),
        traffic: options.traffic,
        starts_tls: options.offers_tls,
        login: Some(Customer::login()),
    };
    let meter = Meter::start(heap);
    let load = load.run().await?;
    let ingest = Ingest::of(&load, &meter.used());
    let expected = load.accepted * options.traffic.recipients as u64;
    let delivery = match options.phase {
        Phase::Ingest => None,
        Phase::Both => Some(meter),
        Phase::Delivery => {
            server.stop().await;
            let meter = Meter::start(heap);
            server.start().await?;
            Some(meter)
        }
    };
    let end_to_end = match delivery {
        None => None,
        Some(meter) => {
            server.wait_for_recipients(expected).await?;
            Some(Delivery::of(server.delivered_recipients(), load.accepted, &meter.used()))
        }
    };
    server.close().await;
    Ok(PipelineReport::new(&options, ingest, end_to_end))
}

pub async fn run_smtp_server(traffic: Traffic, load_generator: &Path, heap: HeapCounter) -> Result<Ingest> {
    let sink = Sink::start(&SinkOptions::default())?;
    let port = sink.address().port();
    let load = LoadProcess { generator: load_generator, port, traffic, starts_tls: false, login: None };
    let meter = Meter::start(heap);
    let load = load.run().await?;
    let ingest = Ingest::of(&load, &meter.used());
    sink.stop().await;
    Ok(ingest)
}
