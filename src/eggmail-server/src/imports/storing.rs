use bytes::Bytes;
use eggmail_core::ids;
use eggmail_import::{MailState, saved_mail};
use eggmail_mime::HeaderList;
use eggmail_mime::line_endings::{BareCr, to_crlf};
use eggmail_storage::records::{
    MailDuplicateRule, MailFlags, MailFolderRole, MailMessageKind, MailStoreResult, Mailbox, NewMailMessage,
};
use time::OffsetDateTime;

use super::Imports;
use super::places::Place;
use crate::error::{Result, ServerError};
use crate::mailboxes::mail_content::{MailContent, Placement};

pub struct FoundMail {
    pub raw: Bytes,
    pub state: MailState,
    pub received_at: Option<OffsetDateTime>,
    pub place: Place,
}

impl FoundMail {
    fn for_mailbox(self, mailbox: &Mailbox, quota_bytes: i64, now: OffsetDateTime) -> NewMailMessage {
        let Self { raw, state, received_at, place } = self;
        let content = MailContent::read(Bytes::from(to_crlf(&raw, BareCr::ConvertToCrlf).into_owned()));
        let received_at = received_at.or_else(|| saved_mail::received_at(&HeaderList::parse(&content.raw)));
        let is_draft = place.role == MailFolderRole::Drafts && state.is_draft;
        let placement = Placement {
            destination: place.destination,
            kind: if is_draft { MailMessageKind::Draft } else { MailMessageKind::Imported },
            flags: flags_of(state),
            received_at: received_at.unwrap_or(now).clamp(OffsetDateTime::UNIX_EPOCH, now),
        };
        let written_to = if place.role == MailFolderRole::Sent { content.contacts() } else { Vec::new() };
        NewMailMessage {
            quota_bytes: Some(quota_bytes),
            duplicate_rule: MailDuplicateRule::SameMessageInMailbox,
            written_to,
            ..content.for_mailbox(ids::new_id_at(now), mailbox, placement)
        }
    }
}

impl Imports {
    pub(super) async fn store(&self, mailbox: &Mailbox, found: Vec<FoundMail>) -> Result<Vec<MailStoreResult>> {
        if found.is_empty() {
            return Ok(Vec::new());
        }

        let quotas = &self.services.quotas;
        let quota_bytes = quotas.limit_of(mailbox).await?;
        let (own, now) = (mailbox.clone(), self.services.clock.now());
        let read = move || found.into_iter().map(|mail| mail.for_mailbox(&own, quota_bytes, now)).collect::<Vec<_>>();
        let messages = tokio::task::spawn_blocking(read).await;
        let messages =
            messages.map_err(|error| ServerError::new("reading imported mail stopped").caused_by(error))?;
        let results = self.services.writer.add(messages).await?;
        let added_bytes = |result: &MailStoreResult| match result {
            MailStoreResult::Stored(stored) => stored.size,
            _ => 0,
        };
        quotas.note_growth(&[(mailbox, results.iter().map(added_bytes).sum())]).await;
        Ok(results)
    }
}

fn flags_of(state: MailState) -> MailFlags {
    let flags = [
        (state.is_seen, MailFlags::SEEN),
        (state.is_flagged, MailFlags::FLAGGED),
        (state.is_answered, MailFlags::ANSWERED),
        (state.is_forwarded, MailFlags::FORWARDED),
        (state.is_draft, MailFlags::DRAFT),
    ];
    flags.into_iter().filter(|(is_set, _)| *is_set).fold(MailFlags::NONE, |all, (_, flag)| all | flag)
}
