use std::fmt;
use std::path::PathBuf;
use std::time::Duration;

use crate::arguments::{Arguments, InvalidArguments};

const SMALLEST_MESSAGE: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encryption {
    None,
    StartTls,
    Implicit,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Amount {
    Messages(u64),
    Duration(Duration),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WeightedSize {
    pub bytes: usize,
    pub weight: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatisticsOptions {
    pub file: PathBuf,
    pub interval: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadOptions {
    pub host: String,
    pub port: u16,
    pub connections: usize,
    pub amount: Amount,
    pub sizes: Vec<WeightedSize>,
    pub recipients: usize,
    pub recipient_domains: Vec<String>,
    pub sender: String,
    pub pipelining: bool,
    pub encryption: Encryption,
    pub login: Option<Login>,
    pub label: String,
    pub server_process: Option<u32>,
    pub reconnects_after_outages: bool,
    pub messages_per_second: Option<f64>,
    pub id_prefix: Option<String>,
    pub first_sequence: u64,
    pub io_timeout: Option<Duration>,
    pub ack_log: Option<PathBuf>,
    pub statistics: Option<StatisticsOptions>,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".to_owned(),
            port: 2525,
            connections: 16,
            amount: Amount::Messages(100_000),
            sizes: vec![WeightedSize { bytes: 2048, weight: 1 }],
            recipients: 1,
            recipient_domains: vec!["dest.test".to_owned()],
            sender: "load@bench.test".to_owned(),
            pipelining: false,
            encryption: Encryption::None,
            login: None,
            label: String::new(),
            server_process: None,
            reconnects_after_outages: false,
            messages_per_second: None,
            id_prefix: None,
            first_sequence: 0,
            io_timeout: None,
            ack_log: None,
            statistics: None,
        }
    }
}

impl LoadOptions {
    pub fn read(arguments: &mut Arguments) -> Result<Self, InvalidArguments> {
        let default = Self::default();
        let size = WeightedSize { bytes: arguments.value_or("size", default.sizes[0].bytes)?, weight: 1 };
        let messages = arguments.value_or("messages", 100_000)?;
        let interval = seconds(arguments, "stats-interval-s")?.unwrap_or(Duration::from_secs(10));
        let statistics = arguments.text("stats-jsonl")?;
        let domains = arguments.text("rcpt-domain")?;
        Ok(Self {
            host: arguments.text_or("host", &default.host)?,
            port: arguments.value_or("port", default.port)?,
            connections: arguments.value_or("connections", default.connections)?,
            amount: seconds(arguments, "duration-s")?.map_or(Amount::Messages(messages), Amount::Duration),
            sizes: arguments.text("size-mix")?.map_or_else(|| Ok(vec![size]), |mix| read_size_mix(&mix))?,
            recipients: arguments.value_or("rcpt", default.recipients)?,
            recipient_domains: domains.map_or(default.recipient_domains, |domains| list_of(&domains)),
            sender: arguments.text_or("from", &default.sender)?,
            pipelining: arguments.flag("pipelining")?,
            encryption: match (arguments.flag("implicit-tls")?, arguments.flag("starttls")?) {
                (true, _) => Encryption::Implicit,
                (false, true) => Encryption::StartTls,
                (false, false) => Encryption::None,
            },
            login: arguments.text("auth")?.map(|login| read_login(&login)).transpose()?,
            label: arguments.text_or("label", "")?,
            server_process: arguments.value("server-pid")?,
            reconnects_after_outages: arguments.flag("persist")?,
            messages_per_second: arguments.value("rate")?.filter(|rate| *rate != 0.0),
            id_prefix: arguments.text("id-prefix")?,
            first_sequence: arguments.value_or("seq-start", 0)?,
            io_timeout: seconds(arguments, "io-timeout-s")?,
            ack_log: arguments.text("ack-log")?.map(PathBuf::from),
            statistics: statistics.map(|file| StatisticsOptions { file: PathBuf::from(file), interval }),
        })
    }

    pub(crate) fn check(&self) -> Result<(), InvalidArguments> {
        let has_a_name = |domain: &String| !domain.is_empty();
        let rules = [
            (self.connections >= 1, "--connections must be at least 1"),
            (self.recipients >= 1, "--rcpt must be at least 1"),
            (
                self.sizes.iter().all(|size| size.bytes >= SMALLEST_MESSAGE),
                "every message must have at least 200 bytes (--size, --size-mix)",
            ),
            (
                !self.recipient_domains.is_empty() && self.recipient_domains.iter().all(has_a_name),
                "--rcpt-domain must name a domain",
            ),
            (self.sender.contains('@'), "--from must be an address"),
            (
                self.messages_per_second.is_none_or(|rate| rate.is_finite() && rate > 0.0),
                "--rate must be a positive number",
            ),
            (
                !self.reconnects_after_outages || matches!(self.amount, Amount::Duration(_)),
                "--persist needs --duration-s",
            ),
            (
                self.ack_log.is_none() || self.id_prefix.is_some(),
                "--ack-log needs --id-prefix (the log names messages by their sequence number)",
            ),
        ];
        match rules.iter().find(|(is_kept, _)| !is_kept) {
            None => Ok(()),
            Some((_, rule)) => Err(InvalidArguments::new(*rule)),
        }
    }

    pub(crate) fn sender_domain(&self) -> &str {
        self.sender.rsplit_once('@').map_or("", |(_, domain)| domain)
    }
}

impl fmt::Display for LoadOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sizes: Vec<String> = self.sizes.iter().map(|size| format!("{}:{}", size.bytes, size.weight)).collect();
        write!(
            f,
            "{} connections to {}:{}, sizes {} B, {} recipients, pipelining {}, encryption {:?}, {:?}",
            self.connections,
            self.host,
            self.port,
            sizes.join(","),
            self.recipients,
            self.pipelining,
            self.encryption,
            self.amount
        )?;
        if let Some(rate) = self.messages_per_second {
            write!(f, ", {rate} messages/s")?;
        }

        f.write_str(if self.reconnects_after_outages { ", persistent" } else { "" })
    }
}

fn seconds(arguments: &mut Arguments, name: &str) -> Result<Option<Duration>, InvalidArguments> {
    let seconds = arguments.value::<f64>(name)?.filter(|seconds| *seconds != 0.0);
    let duration = |seconds| {
        Duration::try_from_secs_f64(seconds).map_err(|_| InvalidArguments::new(format!("--{name} is not a duration")))
    };
    seconds.map(duration).transpose()
}

fn list_of(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect()
}

fn read_login(text: &str) -> Result<Login, InvalidArguments> {
    let (user, password) =
        text.split_once(':').ok_or_else(|| InvalidArguments::new("--auth must be <user>:<password>"))?;
    Ok(Login { user: user.to_owned(), password: password.to_owned() })
}

fn read_size_mix(text: &str) -> Result<Vec<WeightedSize>, InvalidArguments> {
    let read = |entry: &str| {
        let (bytes, weight) = entry.split_once(':')?;
        let size = WeightedSize { bytes: bytes.parse().ok()?, weight: weight.parse().ok()? };
        (size.weight >= 1).then_some(size)
    };
    let entries = list_of(text);
    if entries.is_empty() {
        return Err(InvalidArguments::new("--size-mix is empty"));
    }

    let invalid = |entry: &str| InvalidArguments::new(format!("--size-mix entry '{entry}' is not <bytes>:<weight>"));
    entries.iter().map(|entry| read(entry).ok_or_else(|| invalid(entry))).collect()
}
