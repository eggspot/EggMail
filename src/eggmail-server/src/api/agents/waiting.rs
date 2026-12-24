use std::time::Duration;

use eggmail_mcp::tools::WaitForMessage;
use eggmail_storage::records::{MailMessage, MailMessageKind, MailQuery, Mailbox, MailboxPermission};
use serde::Serialize;
use time::OffsetDateTime;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until};

use super::reading::{ReadMessage, ShownNames, subject_of};
use super::{AgentCall, ToolAnswer, told};
use crate::api::errors::ApiError;
use crate::api::mail::access::folders_of;
use crate::api::mail::events::is_passing;
use crate::api::mail::search::{MAX_ADDRESS_CHARS, MAX_SEARCH_CHARS};
use crate::api::query::parse_time;
use crate::api::text::is_longer_than;

const DEFAULT_WAIT_SECONDS: u32 = 30;
const LONGEST_WAIT_SECONDS: u32 = 50;
const LOOKS_BACK: Duration = Duration::from_mins(1);
const MESSAGES_AT_ONCE: usize = 200;
const MAX_PAGES: usize = 5;
const MAX_MESSAGE_CHARS: usize = 20_000;
const NANOSECONDS_OF_A_MILLISECOND: i128 = 1_000_000;

#[derive(Serialize)]
struct WaitAnswer {
    found: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<ReadMessage>,
}

struct Wanted {
    from: Option<String>,
    subject: Option<String>,
    contains: Option<String>,
    received_after: OffsetDateTime,
}

impl Wanted {
    fn includes(&self, message: &MailMessage) -> bool {
        let has_subject = |wanted: &String| subject_of(message).to_lowercase().contains(wanted);
        message.kind == MailMessageKind::Received
            && milliseconds(message.received_at) > milliseconds(self.received_after)
            && self.subject.as_ref().is_none_or(has_subject)
    }
}

impl AgentCall<'_> {
    pub(super) async fn wait_for_message(&mut self, arguments: WaitForMessage) -> ToolAnswer {
        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Read).await?;
        let seconds = arguments.timeout_seconds.unwrap_or(DEFAULT_WAIT_SECONDS).clamp(1, LONGEST_WAIT_SECONDS);
        let deadline = Instant::now() + Duration::from_secs(u64::from(seconds));
        let wanted = self.wanted(arguments)?;
        let _place = self.api.mail_streams.open(self.caller.person.user_id)?;
        let mut subscription = self.api.mail_watch.subscribe(&[open.mailbox.id]).await?;
        let mut checks = interval(self.api.time_between_mail_checks);
        checks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        checks.tick().await;
        loop {
            if let Some(message) = self.earliest_match(&open.mailbox, &wanted).await? {
                return self.found(&open.mailbox, message).await;
            }

            tokio::select! {
                changed = subscription.changed() => {
                    changed.ok_or_else(|| ApiError::not_ready("The server is stopping."))?;
                }
                _ = checks.tick() => {}
                () = sleep_until(deadline) => return self.nothing_came(),
                () = self.cancelled.cancelled() => return self.nothing_came(),
            }

            self.check_connection(&open.mailbox).await?;
        }
    }

    fn wanted(&mut self, arguments: WaitForMessage) -> Result<Wanted, ApiError> {
        let received_after = match arguments.received_after.as_deref().map(str::trim) {
            None | Some("") => self.api.clock.now() - LOOKS_BACK,
            Some(text) => parse_time(text)
                .ok_or_else(|| ApiError::invalid("received_after", "Must be a time such as 2026-01-31T09:00:00Z."))?,
        };
        let limits = [
            ("from", &arguments.from, MAX_ADDRESS_CHARS),
            ("subject", &arguments.subject, MAX_SEARCH_CHARS),
            ("contains", &arguments.contains, MAX_SEARCH_CHARS),
        ];
        for (name, text, max_chars) in limits {
            let text = text.as_deref().unwrap_or_default();
            if is_longer_than(text, max_chars) {
                return Err(ApiError::invalid(name, format!("At most {max_chars} characters.")));
            }

            self.note.text(name, text);
        }

        let given = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        Ok(Wanted {
            from: given(arguments.from),
            subject: given(arguments.subject).map(|subject| subject.trim().to_lowercase()),
            contains: given(arguments.contains),
            received_after,
        })
    }

    async fn check_connection(&mut self, mailbox: &Mailbox) -> Result<(), ApiError> {
        let caller = match self.api.authenticator.agent_still_there(self.caller.connection.id).await {
            Ok(caller) => caller,
            Err(error) if is_passing(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        self.caller = caller;
        if self.memberships().await?.iter().any(|membership| membership.mailbox.id == mailbox.id) {
            return Ok(());
        }

        Err(ApiError::forbidden("This connection may not use the mailbox any more."))
    }

    async fn earliest_match(&self, mailbox: &Mailbox, wanted: &Wanted) -> Result<Option<MailMessage>, ApiError> {
        let mut query = MailQuery {
            text: wanted.contains.clone(),
            from: wanted.from.clone(),
            after: Some(wanted.received_after),
            includes_discarded: true,
            limit: MESSAGES_AT_ONCE,
            ..MailQuery::default()
        };
        let mut earliest = None;
        for _ in 0..MAX_PAGES {
            let page = self.api.storage.mail.search(mailbox.id, &query).await?;
            earliest = page.items.into_iter().rfind(|message| wanted.includes(message)).or(earliest);
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                break;
            }
        }

        Ok(earliest)
    }

    async fn found(&mut self, mailbox: &Mailbox, message: MailMessage) -> ToolAnswer {
        let folders = folders_of(self.api, mailbox).await?;
        let names = ShownNames::of(self.api, mailbox.id, &folders).await?;
        self.note.text("subject", &subject_of(&message));
        let message = self.read_message(message, &names, MAX_MESSAGE_CHARS).await?;
        told(&WaitAnswer { found: message.is_some(), message })
    }

    fn nothing_came(&mut self) -> ToolAnswer {
        self.note.nothing_happened();
        told(&WaitAnswer { found: false, message: None })
    }
}

fn milliseconds(at: OffsetDateTime) -> i128 {
    at.unix_timestamp_nanos().div_euclid(NANOSECONDS_OF_A_MILLISECOND)
}
