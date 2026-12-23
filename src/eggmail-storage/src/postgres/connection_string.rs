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
    names_a_server: bool,
}

impl ConnectionString {
    pub fn parse(text: &str) -> Result<Self> {
        if is_native(text) { Self::parse_native(text) } else { Self::parse_named(text) }
    }

    pub fn user(&self) -> Option<&str> {
        self.config.get_user()
    }

    pub fn names_a_server(&self) -> bool {
        self.names_a_server
    }

    pub fn verification(&self) -> ServerVerification {
        self.verification
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn on_server(&self, host: &str, port: Option<u16>, database: &str) -> String {
        let config = &self.config;
        let port = port.or_else(|| config.get_ports().first().copied()).unwrap_or(DEFAULT_PORT);
        let password = config.get_password().map(|password| String::from_utf8_lossy(password).into_owned());
        let root_certificate = self.root_certificate.as_ref().map(|path| path.display().to_string());
        let settings = [
            ("Host", Some(host.to_owned())),
            ("Port", Some(port.to_string())),
            ("Database", Some(database.to_owned())),
            ("Username", config.get_user().map(str::to_owned)),
            ("Password", password),
            ("SSL Mode", Some(self.ssl_mode_name().to_owned())),
            ("Root Certificate", root_certificate),
            ("Application Name", config.get_application_name().map(str::to_owned)),
            ("Options", config.get_options().map(str::to_owned)),
            ("Maximum Pool Size", self.max_pool_size.map(|size| size.to_string())),
            ("Command Timeout", self.command_timeout.map(|timeout| timeout.as_secs().to_string())),
            ("Timeout", Some(self.connect_timeout.as_secs().to_string())),
        ];
        let given = settings.into_iter().filter_map(|(name, value)| Some((name, value?)));
        given.map(|(name, value)| format!("{name}=\"{}\"", value.replace('"', "\"\""))).collect::<Vec<_>>().join(";")
    }

    fn ssl_mode_name(&self) -> &'static str {
        match (self.verification, self.config.get_ssl_mode()) {
            (ServerVerification::Authority, _) => "VerifyCA",
            (ServerVerification::AuthorityAndName, _) => "VerifyFull",
            (ServerVerification::None, SslMode::Disable) => "Disable",
            (ServerVerification::None, SslMode::Require) => "Require",
            (ServerVerification::None, _) => "Prefer",
        }
    }

    fn new(config: Config) -> Self {
        Self {
            config,
            verification: ServerVerification::None,
            root_certificate: None,
            max_pool_size: None,
            command_timeout: None,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            names_a_server: false,
        }
    }

    fn parse_native(text: &str) -> Result<Self> {
        let (text, ssl_mode) = take_url_ssl_mode(text.trim());
        let config: Config = text.parse().map_err(|error| {
            StorageError::invalid_input("A PostgreSQL connection string cannot be read.").caused_by(error)
        })?;
        let mut parsed = Self::new(config);
        parsed.names_a_server = !parsed.config.get_hosts().is_empty();
        if let Some(timeout) = parsed.config.get_connect_timeout() {
            parsed.connect_timeout = *timeout;
        }

        if let Some(mode) = ssl_mode {
            parsed.set_ssl_mode(&mode)?;
        }

        Ok(parsed)
    }

    fn parse_named(text: &str) -> Result<Self> {
        let mut settings = named_settings(text)?;
        let mut parsed = Self::new(Config::new());
        let mut take = |names: &[&str]| names.iter().find_map(|name| settings.remove(*name));
        let hosts = take(&["host", "server"]);
        parsed.names_a_server = hosts.as_ref().is_some_and(|hosts| !hosts.trim().is_empty());
        let hosts = hosts.unwrap_or_else(|| "localhost".to_owned());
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
    let is_spaced_list = !text.contains(';') && text.contains(' ');
    is_url(text.trim_start()) || is_spaced_list && text.split_whitespace().all(|setting| setting.contains('='))
}

fn is_url(text: &str) -> bool {
    text.starts_with("postgres://") || text.starts_with("postgresql://")
}

fn take_url_ssl_mode(text: &str) -> (String, Option<String>) {
    let Some((server, query)) = text.split_once('?').filter(|_| is_url(text)) else {
        return (text.to_owned(), None);
    };
    let mode_of = |parameter: &str| {
        let (name, value) = parameter.split_once('=')?;
        name.eq_ignore_ascii_case("sslmode").then(|| value.to_owned())
    };
    let (modes, others): (Vec<&str>, Vec<&str>) =
        query.split('&').partition(|parameter| mode_of(parameter).is_some());
    let mode = modes.last().and_then(|parameter| mode_of(parameter));
    let rest = if others.is_empty() { server.to_owned() } else { format!("{server}?{}", others.join("&")) };
    (rest, mode)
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
    let not_a_number = || format!("{name} in the PostgreSQL connection string is not a number.");
    text.trim().parse().map_err(|_| StorageError::invalid_input(not_a_number()))
}

#[cfg(test)]
mod tests;
