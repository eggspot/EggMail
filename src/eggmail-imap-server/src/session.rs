mod changing;
mod fetching;
mod folders;
mod idling;
mod searching;
mod selecting;
mod sign_in;
mod syncing;

use std::error::Error;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{LogLevel, MemoryReservation, MemoryShare, ServerPhase as Phase};
use tokio::net::TcpStream;
use tokio::sync::watch;
use uuid::Uuid;

use crate::command::{Command, Request};
use crate::connection::{Connection, End, ReadLimits, Received, unless_stopping};
use crate::metrics;
use crate::parser::{BadCommand, parse};
use crate::response::Outcome;
use crate::selected::SelectedFolder;
use crate::server::{Common, LOG_SOURCE};
use crate::service::{Access, ImapMailbox, ImapService, MailboxError};

const MAX_COMMAND: usize = 64 * 1024;
const MAX_BAD_COMMANDS: usize = 20;
const CONTENT_KEPT_FOR: Duration = Duration::from_secs(10);
const CAPABILITIES: &str = "IMAP4rev1 LITERAL+ ID ENABLE IDLE NAMESPACE UIDPLUS MOVE UNSELECT CHILDREN SPECIAL-USE \
    LIST-EXTENDED LIST-STATUS CONDSTORE QRESYNC QUOTA QUOTA=RES-STORAGE";
const LOGGED_OUT: &str = "Goodbye";
const NO_SUCH_MESSAGE: Outcome = Outcome::fixed_bad("There is no message with this number");
const NOTHING_SELECTED: Outcome = Outcome::fixed_bad("No folder is selected");

enum Interruption {
    Refused(Outcome),
    Mailbox(MailboxError),
    End(End),
}

impl From<End> for Interruption {
    fn from(end: End) -> Self {
        Self::End(end)
    }
}

impl From<MailboxError> for Interruption {
    fn from(error: MailboxError) -> Self {
        Self::Mailbox(error)
    }
}

impl From<Outcome> for Interruption {
    fn from(outcome: Outcome) -> Self {
        Self::Refused(outcome)
    }
}

type Obeyed<T = Outcome> = Result<T, Interruption>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Updates {
    Now,
    WhenIdle { with_removals: bool },
    None,
}

fn updates_after(command: &Command) -> Updates {
    match command {
        Command::Noop | Command::Check | Command::Append(_) => Updates::Now,
        Command::Fetch(_) | Command::Store(_) | Command::Search { .. } => {
            Updates::WhenIdle { with_removals: uses_uids(command) }
        }
        Command::Copy(_)
        | Command::Create(_)
        | Command::Delete(_)
        | Command::Rename { .. }
        | Command::SetSubscribed { .. }
        | Command::List(_)
        | Command::Status { .. }
        | Command::GetQuota { .. }
        | Command::GetQuotaRoot { .. } => Updates::WhenIdle { with_removals: true },
        _ => Updates::None,
    }
}

fn uses_uids(command: &Command) -> bool {
    use crate::command::Numbering::Uid;
    match command {
        Command::Fetch(fetching) => fetching.numbering == Uid,
        Command::Store(storing) => storing.numbering == Uid,
        Command::Search { numbering, .. } => *numbering == Uid,
        _ => false,
    }
}

pub(crate) async fn converse<S: ImapService>(
    common: Arc<Common>,
    service: Arc<S>,
    stream: TcpStream,
    remote: SocketAddr,
    mut phase: watch::Receiver<Phase>,
) {
    metrics::CONNECTIONS.add(1);
    let mut connection = Connection::new(stream, common.options.write_timeout, phase.clone());
    if !connection.start_tls(&common.tls, common.options.tls_handshake_timeout).await {
        metrics::TLS_FAILURES.add(1);
        let message = format!("connection from {remote}: TLS handshake failed");
        common.log.write(LogLevel::Debug, LOG_SOURCE, &message, None);
        return;
    }

    let memory = common.memory_for(remote);
    let end = match sign_in::sign_in(&common, &*service, &mut connection, &memory, remote.ip(), &mut phase).await {
        Ok(mailbox) => {
            let _active = metrics::ACTIVE_SESSIONS.raised();
            Session::new(&common, &mut connection, mailbox, memory, phase).run().await
        }
        Err(end) => end,
    };
    if let End::Saying(farewell) = end {
        connection.say(&format!("* BYE {farewell}"));
    }

    connection.close().await;
}

struct OpenContent {
    message: Uuid,
    content: Bytes,
    part: Option<(String, std::ops::Range<usize>)>,
    _memory: MemoryReservation,
}

struct Session<'c, M> {
    common: &'c Common,
    connection: &'c mut Connection,
    mailbox: M,
    memory: MemoryShare,
    phase: watch::Receiver<Phase>,
    access: Access,
    access_checked_at: Duration,
    selected: Option<SelectedFolder>,
    uses_mod_sequences: bool,
    uses_quick_resync: bool,
    open_content: Option<OpenContent>,
    bad_commands: usize,
}

impl<'c, M: ImapMailbox> Session<'c, M> {
    fn new(
        common: &'c Common,
        connection: &'c mut Connection,
        mailbox: M,
        memory: MemoryShare,
        phase: watch::Receiver<Phase>,
    ) -> Self {
        Self {
            common,
            connection,
            mailbox,
            memory,
            phase,
            access: Access::ReadOnly,
            access_checked_at: Duration::ZERO,
            selected: None,
            uses_mod_sequences: false,
            uses_quick_resync: false,
            open_content: None,
            bad_commands: 0,
        }
    }

    async fn run(mut self) -> End {
        loop {
            if let Err(end) = self.exchange().await {
                return end;
            }
        }
    }

    async fn exchange(&mut self) -> Result<(), End> {
        self.connection.flush().await?;
        if self.open_content.is_some() && !self.connection.hears_within(CONTENT_KEPT_FOR).await? {
            self.open_content = None;
        }

        let limits = ReadLimits {
            max_command: MAX_COMMAND,
            max_literal: MAX_COMMAND as u64,
            max_message: Some(self.common.options.max_message_size),
        };
        let time_limit = self.common.options.inactivity_timeout;
        let received = self.connection.read_command(&limits, &self.memory, time_limit).await?;
        metrics::COMMANDS.add(1);
        match received {
            Received::Refused { tag, outcome } => self.connection.answer(&tag, &outcome),
            Received::Command { line, memory } => {
                let answered = match parse(line) {
                    Ok(request) => self.answer(request).await,
                    Err(error) => self.refuse(&error),
                };
                drop(memory);
                answered?;
            }
        }

        Ok(())
    }

    fn refuse(&mut self, error: &BadCommand) -> Result<(), End> {
        self.connection.answer(error.tag.as_deref().unwrap_or("*"), &Outcome::bad(error.reason));
        self.count_bad_command()
    }

    fn count_bad_command(&mut self) -> Result<(), End> {
        metrics::BAD_COMMANDS.add(1);
        self.bad_commands += 1;
        if self.bad_commands >= MAX_BAD_COMMANDS { Err(End::Saying("Too many bad commands")) } else { Ok(()) }
    }

    async fn answer(&mut self, request: Request) -> Result<(), End> {
        let Request { tag, command } = request;
        if command == Command::Logout {
            self.connection.say(&format!("* BYE {LOGGED_OUT}"));
            self.connection.answer(&tag, &Outcome::ok(LOGGED_OUT));
            self.connection.flush().await?;
            return Err(End::Disconnected);
        }

        if !matches!(command, Command::Fetch(_)) {
            self.open_content = None;
        }

        let updates = updates_after(&command);
        let mut phase = self.phase.clone();
        let outcome = match unless_stopping(&mut phase, self.obey(command)).await? {
            Ok(outcome) => outcome,
            Err(interruption) => self.outcome_of(interruption)?,
        };
        let with_removals = match updates {
            Updates::Now => Some(true),
            Updates::WhenIdle { with_removals } if !self.connection.has_unread_input() => Some(with_removals),
            Updates::WhenIdle { .. } | Updates::None => None,
        };
        if let Some(with_removals) = with_removals {
            let sent = unless_stopping(&mut phase, self.send_updates(with_removals)).await?;
            sent.or_else(|interruption| self.outcome_of(interruption).map(drop))?;
        }

        self.connection.answer(&tag, &outcome);
        if outcome.is_bad() { self.count_bad_command() } else { Ok(()) }
    }

    fn outcome_of(&self, interruption: Interruption) -> Result<Outcome, End> {
        let error = match interruption {
            Interruption::End(end) => return Err(end),
            Interruption::Refused(outcome) => return Ok(outcome),
            Interruption::Mailbox(error) => error,
        };
        let code = match &error {
            MailboxError::FolderNotFound => "NONEXISTENT",
            MailboxError::FolderExists => "ALREADYEXISTS",
            MailboxError::OverQuota => "OVERQUOTA",
            MailboxError::NotPossible(_) => "CANNOT",
            MailboxError::LimitReached(_) => "LIMIT",
            MailboxError::Unavailable(_) => {
                self.common.log.write(LogLevel::Warning, LOG_SOURCE, "a command failed", error.source());
                "UNAVAILABLE"
            }
        };
        Ok(Outcome::no(error.to_string()).with_code(code))
    }

    async fn obey(&mut self, command: Command) -> Obeyed {
        self.check_access().await?;
        match command {
            Command::Capability => {
                self.connection.say(&format!("* CAPABILITY {CAPABILITIES}"));
                Ok(Outcome::ok("These are the capabilities"))
            }
            Command::Identify => Ok(self.identify()),
            Command::Noop | Command::Check | Command::Logout => Ok(Outcome::ok("Done")),
            Command::StartTls | Command::Authenticate { .. } | Command::Login { .. } => {
                Ok(Outcome::bad("You are signed in already"))
            }
            Command::Enable(capabilities) => Ok(self.enable(&capabilities)),
            Command::Select(selecting) => self.select(selecting).await,
            Command::Close => self.close_folder().await,
            Command::Unselect => self.unselect(),
            Command::Create(name) => self.create_folder(&name).await,
            Command::Delete(name) => self.delete_folder(&name).await,
            Command::Rename { from, to } => self.rename_folder(&from, &to).await,
            Command::SetSubscribed { folder, is_subscribed } => self.set_subscribed(&folder, is_subscribed).await,
            Command::List(listing) => self.list(&listing).await,
            Command::Namespace => {
                self.connection.say("* NAMESPACE ((\"\" \"/\")) NIL NIL");
                Ok(Outcome::ok("There is one namespace"))
            }
            Command::Status { folder, items } => self.status(&folder, &items).await,
            Command::GetQuota { root } => self.quota(&root).await,
            Command::GetQuotaRoot { folder } => self.quota_root(&folder).await,
            Command::Append(appending) => self.append(*appending).await,
            Command::Idle => self.idle().await,
            Command::Expunge { uids } => self.expunge(uids.as_ref()).await,
            Command::Search { numbering, criterion } => self.search(numbering, &criterion).await,
            Command::SearchInUnknownCharset => {
                let code = "BADCHARSET (US-ASCII UTF-8)";
                Ok(Outcome::no("Searches are read as UTF-8 only").with_code(code))
            }
            Command::Fetch(fetching) => self.fetch(&fetching).await,
            Command::Store(storing) => self.store(&storing).await,
            Command::Copy(copying) => self.copy(&copying).await,
        }
    }

    fn identify(&mut self) -> Outcome {
        self.connection.say(&format!("* ID (\"name\" \"{}\")", self.common.options.product_name));
        Outcome::ok("Nice to meet you")
    }

    fn enable(&mut self, capabilities: &[String]) -> Outcome {
        let mut enabled = String::new();
        for capability in capabilities {
            match capability.as_str() {
                "CONDSTORE" => self.uses_mod_sequences = true,
                "QRESYNC" => {
                    self.uses_mod_sequences = true;
                    self.uses_quick_resync = true;
                }
                _ => continue,
            }

            enabled.push(' ');
            enabled.push_str(capability);
        }

        self.connection.say(&format!("* ENABLED{enabled}"));
        Outcome::ok("Done")
    }

    async fn check_access(&mut self) -> Obeyed<()> {
        let clock = &self.common.clock;
        let is_known = self.access_checked_at > Duration::ZERO;
        if is_known && clock.elapsed_since(self.access_checked_at) < self.common.options.access_check_interval {
            return Ok(());
        }

        self.access = self.mailbox.access().await?;
        self.access_checked_at = clock.monotonic().max(Duration::from_nanos(1));
        if self.access == Access::Ended {
            return Err(End::Saying("You no longer have access to this mailbox").into());
        }

        Ok(())
    }

    fn require_write_access(&self) -> Obeyed<()> {
        if self.access == Access::ReadWrite {
            return Ok(());
        }

        Err(Outcome::no("You may only read this mailbox").with_code("NOPERM").into())
    }

    fn selected_folder(&self) -> Obeyed<&SelectedFolder> {
        self.selected.as_ref().ok_or(Interruption::Refused(NOTHING_SELECTED))
    }

    fn changeable_folder(&self) -> Obeyed<&SelectedFolder> {
        let selected = self.selected_folder()?;
        self.require_write_access()?;
        if selected.is_read_only {
            return Err(Outcome::no("The folder is open for reading only").with_code("CANNOT").into());
        }

        Ok(selected)
    }
}
