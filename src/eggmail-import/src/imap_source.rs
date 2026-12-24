use std::error::Error;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_mime::{date, modified_utf7};
use eggmail_smtp_protocol::PlainCredentials;
use eggmail_smtp_protocol::sasl::encode_base64;
use rustls::ClientConfig;
use time::OffsetDateTime;

use crate::imap_connection::Connection;
use crate::imap_response::{Response, Status, StatusKind, Value};
use crate::saved_mail::MailState;

const SEPARATOR: &str = "/";
const SIGN_IN_LATER: [&str; 6] = ["UNAVAILABLE", "INUSE", "LIMIT", "SERVERBUG", "THROTTLED", "OVERQUOTA"];
const NO_FOLDER: [&str; 2] = ["\\Noselect", "\\NonExistent"];

#[derive(Debug)]
pub enum ImapError {
    Unreachable(io::Error),
    NotSecure(io::Error),
    NoEncryptionOffered,
    SignInRefused(String),
    Refused(String),
    Unexpected(&'static str),
    Disconnected(io::Error),
    TimedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImapSecurity {
    Tls,
    StartTls,
}

#[derive(Debug, Clone, Copy)]
pub struct ImapServer<'a> {
    pub name: &'a str,
    pub addresses: &'a [SocketAddr],
    pub security: ImapSecurity,
}

#[derive(Clone)]
pub struct ImapSourceOptions {
    pub tls: Arc<ClientConfig>,
    pub max_message_bytes: u64,
    pub time_limit: Duration,
}

pub enum Credentials<'a> {
    Password { user_name: &'a str, password: &'a str },
    AccessToken { user_name: &'a str, token: &'a str },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFolder {
    pub id: String,
    pub name: String,
    pub attributes: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenFolder {
    pub uid_validity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageDetails {
    pub uid: u32,
    pub size: u64,
    pub state: MailState,
    pub received_at: Option<OffsetDateTime>,
    pub header: Bytes,
}

pub struct ImapSource {
    connection: Connection,
    capabilities: Vec<String>,
    commands: u32,
}

#[derive(Default)]
struct Answer {
    statuses: Vec<Status>,
    data: Vec<Vec<Value>>,
}

impl fmt::Display for ImapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unreachable(error) => write!(f, "the mail server cannot be reached: {error}"),
            Self::NotSecure(error) => write!(f, "the mail server cannot be trusted: {error}"),
            Self::NoEncryptionOffered => f.write_str("the mail server offers no encryption"),
            Self::SignInRefused(text) => write!(f, "the mail server refused the sign-in: {text}"),
            Self::Refused(text) => write!(f, "the mail server refused a request: {text}"),
            Self::Unexpected(what) => write!(f, "the mail server sent {what}"),
            Self::Disconnected(error) => write!(f, "the connection to the mail server broke: {error}"),
            Self::TimedOut => f.write_str("the mail server did not answer in time"),
        }
    }
}

impl Error for ImapError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Unreachable(error) | Self::NotSecure(error) | Self::Disconnected(error) => Some(error),
            _ => None,
        }
    }
}

impl ImapError {
    fn of_sign_in(self) -> Self {
        let Self::Refused(text) = self else {
            return self;
        };
        let code = text.strip_prefix('[').and_then(|text| text.split([']', ' ']).next()).unwrap_or_default();
        let is_temporary = SIGN_IN_LATER.iter().any(|later| code.eq_ignore_ascii_case(later))
            || text.to_ascii_lowercase().contains("too many");
        if is_temporary { Self::Refused(text) } else { Self::SignInRefused(text) }
    }
}

impl ImapSource {
    pub async fn connect(server: ImapServer<'_>, options: &ImapSourceOptions) -> Result<Self, ImapError> {
        let ImapSourceOptions { tls, max_message_bytes, time_limit } = options;
        let connection = Connection::open(server.addresses, *max_message_bytes, *time_limit).await?;
        let mut source = Self { connection, capabilities: Vec::new(), commands: 0 };
        match server.security {
            ImapSecurity::Tls => {
                source.connection.start_tls(Arc::clone(tls), server.name).await?;
                source.greeting().await?;
            }
            ImapSecurity::StartTls => {
                source.greeting().await?;
                source.ask_capabilities().await?;
                if !source.can("STARTTLS") {
                    return Err(ImapError::NoEncryptionOffered);
                }

                source.command("STARTTLS").await?;
                source.connection.start_tls(Arc::clone(tls), server.name).await?;
            }
        }

        source.ask_capabilities().await?;
        Ok(source)
    }

    pub async fn sign_in(&mut self, credentials: Credentials<'_>) -> Result<(), ImapError> {
        let is_usable = |text: &str| !text.is_empty() && !text.chars().any(char::is_control);
        let outcome = match credentials {
            Credentials::Password { user_name, password } if is_usable(user_name) && is_usable(password) => {
                let is_plain_text = user_name.is_ascii() && password.is_ascii();
                if (is_plain_text && !self.can("LOGINDISABLED")) || !self.can("AUTH=PLAIN") {
                    self.command(&format!("LOGIN {} {}", quoted(user_name), quoted(password))).await.map(drop)
                } else {
                    let credentials = PlainCredentials {
                        authorization_id: String::new(),
                        user_name: user_name.to_owned(),
                        password: password.to_owned(),
                    };
                    self.authenticate("PLAIN", &credentials.initial_response()).await
                }
            }
            Credentials::AccessToken { user_name, token } if is_usable(user_name) && is_usable(token) => {
                let response = encode_base64(&format!("user={user_name}\u{1}auth=Bearer {token}\u{1}\u{1}"));
                self.authenticate("XOAUTH2", &response).await
            }
            _ => return Err(ImapError::SignInRefused("the user name or the password cannot be sent".to_owned())),
        };
        outcome.map_err(ImapError::of_sign_in)?;
        self.ask_capabilities().await?;
        if self.can("ID") {
            self.command("ID (\"name\" \"EggMail\")").await?;
        }

        Ok(())
    }

    pub async fn folders(&mut self) -> Result<Vec<SourceFolder>, ImapError> {
        let tells_use = self.can("SPECIAL-USE") && self.can("LIST-EXTENDED");
        let command = if tells_use { "LIST \"\" \"*\" RETURN (SPECIAL-USE)" } else { "LIST \"\" \"*\"" };
        let answer = self.command(command).await?;
        let mut folders: Vec<SourceFolder> = answer.data.iter().filter_map(|values| folder_of(values)).collect();
        folders.dedup_by(|folder, previous| folder.id == previous.id);
        Ok(folders)
    }

    pub async fn open(&mut self, folder_id: &str) -> Result<OpenFolder, ImapError> {
        let answer = self.command(&format!("EXAMINE {}", quoted(folder_id))).await?;
        let uid_validity = answer.statuses.iter().find_map(|status| status.number_in("UIDVALIDITY"));
        Ok(OpenFolder { uid_validity: uid_validity.unwrap_or(0) })
    }

    pub async fn uids_after(&mut self, last_uid: u32) -> Result<Vec<u32>, ImapError> {
        let Some(first) = last_uid.checked_add(1) else {
            return Ok(Vec::new());
        };
        let answer = self.command(&format!("UID SEARCH UID {first}:*")).await?;
        let found = answer.data.iter().filter(|values| is_named(values, "SEARCH")).flat_map(|values| &values[1..]);
        let mut uids: Vec<u32> = found.filter_map(|value| u32::try_from(value.number()?).ok()).collect();
        uids.retain(|uid| *uid > last_uid);
        uids.sort_unstable();
        uids.dedup();
        Ok(uids)
    }

    pub async fn details(&mut self, uids: &[u32]) -> Result<Vec<MessageDetails>, ImapError> {
        let items = "(UID RFC822.SIZE FLAGS INTERNALDATE BODY.PEEK[HEADER.FIELDS (MESSAGE-ID)])";
        let answer = self.command(&format!("UID FETCH {} {items}", set_of(uids))).await?;
        let mut details: Vec<_> = answer.data.iter().filter_map(|values| details_of(values)).collect();
        details.retain(|details| uids.contains(&details.uid));
        details.sort_unstable_by_key(|details| details.uid);
        details.dedup_by_key(|details| details.uid);
        Ok(details)
    }

    pub async fn messages(&mut self, uids: &[u32]) -> Result<Vec<(u32, Bytes)>, ImapError> {
        let answer = self.command(&format!("UID FETCH {} (UID BODY.PEEK[])", set_of(uids))).await?;
        let message_of = |values: &Vec<Value>| -> Option<(u32, Bytes)> {
            let items = fetched(values)?;
            Some((item(items, "UID")?.number()?.try_into().ok()?, item(items, "BODY[]")?.bytes()?))
        };
        Ok(answer.data.iter().filter_map(message_of).filter(|(uid, _)| uids.contains(uid)).collect())
    }

    pub async fn sign_out(mut self) {
        let _ = self.command("LOGOUT").await;
    }

    fn can(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|known| known.eq_ignore_ascii_case(capability))
    }

    async fn greeting(&mut self) -> Result<(), ImapError> {
        self.connection.expect_answer();
        match self.connection.response().await? {
            Response::Untagged(Status { kind: StatusKind::Ok, .. }) => Ok(()),
            Response::Untagged(status) => Err(ImapError::Refused(status.text)),
            _ => Err(ImapError::Unexpected("no greeting")),
        }
    }

    async fn ask_capabilities(&mut self) -> Result<(), ImapError> {
        let answer = self.command("CAPABILITY").await?;
        let told = answer.data.iter().filter(|values| is_named(values, "CAPABILITY")).flat_map(|values| &values[1..]);
        self.capabilities = told.filter_map(Value::word).map(str::to_owned).collect();
        Ok(())
    }

    async fn authenticate(&mut self, mechanism: &str, response: &str) -> Result<(), ImapError> {
        let is_sent_at_once = self.can("SASL-IR");
        let command = if is_sent_at_once {
            format!("AUTHENTICATE {mechanism} {response}")
        } else {
            format!("AUTHENTICATE {mechanism}")
        };
        let mut answers = if is_sent_at_once { vec![""] } else { vec!["", response] };
        let tag = self.start(&command).await?;
        self.finish(&tag, &mut answers).await.map(drop)
    }

    async fn command(&mut self, command: &str) -> Result<Answer, ImapError> {
        let tag = self.start(command).await?;
        self.finish(&tag, &mut Vec::new()).await
    }

    async fn start(&mut self, command: &str) -> Result<String, ImapError> {
        self.commands += 1;
        let tag = format!("e{}", self.commands);
        self.connection.expect_answer();
        self.connection.send(&format!("{tag} {command}")).await?;
        Ok(tag)
    }

    async fn finish(&mut self, tag: &str, continuations: &mut Vec<&str>) -> Result<Answer, ImapError> {
        let mut answer = Answer::default();
        loop {
            match self.connection.response().await? {
                Response::Continue => {
                    let line = continuations.pop().ok_or(ImapError::Unexpected("a question nobody expects"))?;
                    self.connection.send(line).await?;
                }
                Response::Untagged(status) => answer.statuses.push(status),
                Response::Data(values) => answer.data.push(values),
                Response::Tagged(answered, status) if answered == tag => {
                    return if status.kind == StatusKind::Ok { Ok(answer) } else { Err(refusal(status)) };
                }
                Response::Tagged(..) => return Err(ImapError::Unexpected("an answer to another command")),
            }
        }
    }
}

fn refusal(status: Status) -> ImapError {
    let code = status.code.clone().map(|code| format!("[{code}] ")).unwrap_or_default();
    let text: String = format!("{code}{}", status.text).chars().filter(|c| !c.is_control()).take(200).collect();
    ImapError::Refused(text)
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn is_named(values: &[Value], name: &str) -> bool {
    values.first().and_then(Value::word).is_some_and(|word| word.eq_ignore_ascii_case(name))
}

fn folder_of(values: &[Value]) -> Option<SourceFolder> {
    let [_, attributes, separator, name] = values.get(..4).filter(|values| is_named(values, "LIST"))? else {
        return None;
    };
    let (id, attributes) = (name.text()?, attributes.words());
    let is_no_folder = |attribute: &String| NO_FOLDER.iter().any(|name| attribute.eq_ignore_ascii_case(name));
    if id.is_empty() || id.chars().any(char::is_control) || attributes.iter().any(is_no_folder) {
        return None;
    }

    let decoded = modified_utf7::decode(&id).unwrap_or_else(|| id.clone());
    let name = match separator.text() {
        Some(separator) if separator != SEPARATOR && !separator.is_empty() => {
            decoded.replace(SEPARATOR, "-").replace(&separator, SEPARATOR)
        }
        _ => decoded,
    };
    Some(SourceFolder { id, name, attributes })
}

fn fetched(values: &[Value]) -> Option<&[Value]> {
    match values {
        [_, what, items, ..] if what.word()?.eq_ignore_ascii_case("FETCH") => Some(items.list()),
        _ => None,
    }
}

fn item<'v>(items: &'v [Value], name: &str) -> Option<&'v Value> {
    let is_name = |pair: &&[Value; 2]| pair[0].word().is_some_and(|word| word.eq_ignore_ascii_case(name));
    items.as_chunks().0.iter().find(is_name).map(|pair| &pair[1])
}

fn details_of(values: &[Value]) -> Option<MessageDetails> {
    let items = fetched(values)?;
    let flags = item(items, "FLAGS").map(Value::words).unwrap_or_default();
    let is_header = |pair: &&[Value; 2]| pair[0].word().is_some_and(|word| word.starts_with("BODY["));
    let header = items.as_chunks().0.iter().find(is_header).and_then(|pair| pair[1].bytes());
    Some(MessageDetails {
        uid: item(items, "UID")?.number()?.try_into().ok()?,
        size: item(items, "RFC822.SIZE")?.number()?,
        state: MailState::of_flags(&flags),
        received_at: item(items, "INTERNALDATE").and_then(|value| internal_date(&value.text()?)),
        header: header.unwrap_or_default(),
    })
}

fn internal_date(text: &str) -> Option<OffsetDateTime> {
    date::parse(&text.trim().replacen('-', " ", 2))
}

fn set_of(uids: &[u32]) -> String {
    let runs = uids.chunk_by(|uid, next| *next == uid + 1);
    let written = runs.map(|run| match run {
        [only] => only.to_string(),
        run => format!("{}:{}", run[0], run[run.len() - 1]),
    });
    written.collect::<Vec<_>>().join(",")
}
