use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

use tokio_postgres::Config;
use tokio_postgres::config::SslMode;

use crate::error::{Result, StorageError};

const DEFAULT_PORT: u16 = 5432;
const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServerVerification {
    #[default]
    None,
    Authority,
    AuthorityAndName,
}

#[derive(Clone)]
pub struct ConnectionString {
    pub(crate) config: Config,
    pub(crate) verification: ServerVerification,
    pub(crate) root_certificate: Option<PathBuf>,
    pub(crate) max_pool_size: Option<usize>,
    pub(crate) command_timeout: Option<Duration>,
    pub(crate) connect_timeout: Duration,
}

impl ConnectionString {
    pub fn parse(text: &str) -> Result<Self> {
        if is_native(text) { Self::parse_native(text) } else { Self::parse_named(text) }
    }

    pub fn user(&self) -> Option<&str> {
        self.config.get_user()
    }

    pub fn verification(&self) -> ServerVerification {
        self.verification
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    fn new(config: Config) -> Self {
        Self {
            config,
            verification: ServerVerification::None,
            root_certificate: None,
            max_pool_size: None,
            command_timeout: None,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
        }
    }

    fn parse_native(text: &str) -> Result<Self> {
        let config: Config = text.parse().map_err(|error| {
            StorageError::invalid_input("A PostgreSQL connection string cannot be read.").caused_by(error)
        })?;
        Ok(Self::new(config))
    }

    fn parse_named(text: &str) -> Result<Self> {
        let mut settings = named_settings(text)?;
        let mut parsed = Self::new(Config::new());
        let mut take = |names: &[&str]| names.iter().find_map(|name| settings.remove(*name));
        let hosts = take(&["host", "server"]).unwrap_or_else(|| "localhost".to_owned());
        let shared_port = take(&["port"]).map(|port| number(&port, "Port")).transpose()?.unwrap_or(DEFAULT_PORT);
        for host in hosts.split(',').map(str::trim) {
            let with_port = host.rsplit_once(':').filter(|(name, _)| !name.contains(':'));
            match with_port.and_then(|(name, port)| Some((name, port.parse::<u16>().ok()?))) {
                Some((name, port)) => parsed.config.host(name).port(port),
                None => parsed.config.host(host).port(shared_port),
            };
        }

        if let Some(user) = take(&["username", "userid", "user", "uid"]) {
            parsed.config.user(user);
        }

        if let Some(password) = take(&["password", "pwd"]) {
            parsed.config.password(password);
        }

        if let Some(database) = take(&["database", "db"]) {
            parsed.config.dbname(database);
        }

        if let Some(name) = take(&["applicationname"]) {
            parsed.config.application_name(name);
        }

        if let Some(options) = take(&["options"]) {
            parsed.config.options(options);
        }

        if let Some(mode) = take(&["sslmode"]) {
            parsed.set_ssl_mode(&mode)?;
        }

        parsed.root_certificate = take(&["rootcertificate"]).map(PathBuf::from);
        if let Some(size) = take(&["maximumpoolsize", "maxpoolsize"]) {
            parsed.max_pool_size = Some(number(&size, "Maximum Pool Size")?);
        }

        if let Some(seconds) = take(&["commandtimeout"]) {
            parsed.command_timeout = Some(Duration::from_secs(number(&seconds, "Command Timeout")?));
        }

        if let Some(seconds) = take(&["timeout"]) {
            parsed.connect_timeout = Duration::from_secs(number(&seconds, "Timeout")?);
        }

        Ok(parsed)
    }

    fn set_ssl_mode(&mut self, mode: &str) -> Result<()> {
        let (ssl_mode, verification) = match compact_name(mode).as_str() {
            "disable" => (SslMode::Disable, ServerVerification::None),
            "allow" | "prefer" => (SslMode::Prefer, ServerVerification::None),
            "require" => (SslMode::Require, ServerVerification::None),
            "verifyca" => (SslMode::Require, ServerVerification::Authority),
            "verifyfull" => (SslMode::Require, ServerVerification::AuthorityAndName),
            _ => {
                return Err(StorageError::invalid_input(format!(
                    "The PostgreSQL connection string has an unknown SSL Mode '{mode}'."
                )));
            }
        };
        self.config.ssl_mode(ssl_mode);
        self.verification = verification;
        Ok(())
    }
}

fn is_native(text: &str) -> bool {
    let text = text.trim_start();
    text.starts_with("postgres://") || text.starts_with("postgresql://") || !text.contains(';') && text.contains(" ")
        && text.split_whitespace().all(|setting| setting.contains('='))
}

fn named_settings(text: &str) -> Result<HashMap<String, String>> {
    let mut settings = HashMap::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (name, after_name) = rest
            .split_once('=')
            .ok_or_else(|| StorageError::invalid_input("A PostgreSQL connection string needs name=value pairs."))?;
        let (value, after_value) = take_value(after_name.trim_start())?;
        settings.insert(compact_name(name), value);
        rest = after_value.trim_start_matches([';', ' ']);
    }

    Ok(settings)
}

fn take_value(text: &str) -> Result<(String, &str)> {
    let Some(quote) = text.chars().next().filter(|character| matches!(character, '"' | '\'')) else {
        let end = text.find(';').unwrap_or(text.len());
        return Ok((text[..end].trim_end().to_owned(), &text[end..]));
    };
    let mut value = String::new();
    let mut characters = text.char_indices().skip(1).peekable();
    while let Some((position, character)) = characters.next() {
        if character != quote {
            value.push(character);
        } else if characters.next_if(|(_, next)| *next == quote).is_some() {
            value.push(quote);
        } else {
            return Ok((value, &text[position + quote.len_utf8()..]));
        }
    }

    Err(StorageError::invalid_input("A PostgreSQL connection string has a quote that does not end."))
}

fn compact_name(name: &str) -> String {
    name.chars().filter(|character| character.is_alphanumeric()).collect::<String>().to_lowercase()
}

fn number<T: std::str::FromStr>(text: &str, name: &str) -> Result<T> {
    text.trim()
        .parse()
        .map_err(|_| StorageError::invalid_input(format!("{name} in the PostgreSQL connection string is not a number.")))
}

#[cfg(test)]
mod tests;
