use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::metrics::{Counter, Histogram, Instrument};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::error::{Result, ServerError};
use crate::settings::virus_scan::{InfectedMailRule, VirusScanSettings, WhenUnavailable};

const LOG_SOURCE: &str = "virus scan";
const CHUNK_BYTES: usize = 64 * 1024;
const LONGEST_ANSWER: u64 = 4096;
const LONGEST_NAME: usize = 100;

pub static SCANS: Counter = Counter::labeled(
    "mta.virus.scans",
    "{message}",
    "Messages the virus scanner looked at by result (clean, infected, unavailable)",
    &["result"],
);
pub static SCAN_DURATION: Histogram =
    Histogram::of_seconds("mta.virus.scan.duration", "Time the virus scanner took for one message", &[]);
pub static INSTRUMENTS: [Instrument; 2] = [Instrument::Counter(&SCANS), Instrument::Histogram(&SCAN_DURATION)];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanResult {
    Clean,
    Infected(String),
    TryLater,
}

pub struct VirusScanner {
    host: String,
    port: u16,
    timeout: Duration,
    pub infected_mail: InfectedMailRule,
    when_unavailable: WhenUnavailable,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
}

impl VirusScanner {
    pub fn of_settings(settings: &VirusScanSettings, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Option<Self> {
        let (host, port) = settings.host_and_port()?;
        Some(Self {
            host,
            port,
            timeout: settings.timeout,
            infected_mail: settings.infected_mail,
            when_unavailable: settings.when_unavailable,
            clock,
            log,
        })
    }

    pub async fn scan(&self, message: &Bytes) -> ScanResult {
        let started = self.clock.monotonic();
        let answered = timeout(self.timeout, self.ask(message)).await;
        let answered = answered.unwrap_or_else(|_| Err(ServerError::new("the virus scanner did not answer in time")));
        SCAN_DURATION.record(self.clock.elapsed_since(started).as_secs_f64());
        let result = match answered {
            Ok(None) => ScanResult::Clean,
            Ok(Some(name)) => ScanResult::Infected(name),
            Err(error) => {
                SCANS.add_for(&["unavailable"], 1);
                let is_delivered = self.when_unavailable == WhenUnavailable::Deliver;
                let what = if is_delivered { "is delivered unchecked" } else { "has to come again" };
                let text = format!("the virus scanner gave no answer; the message {what}");
                self.log.write(LogLevel::Warning, LOG_SOURCE, &text, Some(&error));
                return if is_delivered { ScanResult::Clean } else { ScanResult::TryLater };
            }
        };
        SCANS.add_for(&[if result == ScanResult::Clean { "clean" } else { "infected" }], 1);
        result
    }

    async fn ask(&self, message: &Bytes) -> Result<Option<String>> {
        let failed = |error: std::io::Error| ServerError::new("the virus scanner cannot be reached").caused_by(error);
        let mut stream = TcpStream::connect((self.host.as_str(), self.port)).await.map_err(failed)?;
        stream.write_all(b"zINSTREAM\0").await.map_err(failed)?;
        for chunk in message.chunks(CHUNK_BYTES) {
            stream.write_all(&(chunk.len() as u32).to_be_bytes()).await.map_err(failed)?;
            stream.write_all(chunk).await.map_err(failed)?;
        }

        stream.write_all(&0_u32.to_be_bytes()).await.map_err(failed)?;
        let mut answer = Vec::new();
        stream.take(LONGEST_ANSWER).read_to_end(&mut answer).await.map_err(failed)?;
        verdict_of(&String::from_utf8_lossy(&answer))
    }
}

fn verdict_of(answer: &str) -> Result<Option<String>> {
    let answer = answer.trim_matches(['\0', '\n', '\r', ' ']);
    let verdict = answer.strip_prefix("stream:").unwrap_or(answer).trim();
    if verdict == "OK" {
        return Ok(None);
    }

    match verdict.strip_suffix("FOUND") {
        Some(name) => Ok(Some(name.trim().chars().take(LONGEST_NAME).collect())),
        None => Err(ServerError::new(format!("the virus scanner answered '{verdict}'"))),
    }
}

#[cfg(test)]
mod tests;
