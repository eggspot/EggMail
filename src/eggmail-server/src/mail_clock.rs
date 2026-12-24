use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_core::log::LogLevel;
use eggmail_mime::builder::{MessageBuilder, MessageBuilderOptions};
use eggmail_mime::{Mailbox as MailAddress, MimeError};
use eggmail_storage::records::{
    DashboardRole, MailDestination, MailDuplicateRule, MailFlags, MailFolderRole, MailMessage, MailMessageKind,
    MailTimer, MailTimerKind, MailUpdate, Mailbox, MailboxPermission, MailboxStatus, NewMailMessage, Tenant,
};
use time::OffsetDateTime;
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

use crate::api::Api;
use crate::api::errors::{ApiError, ErrorCode};
use crate::api::mail::later::{send_waiting_draft, take_back};
use crate::error::{Result, ServerError};
use crate::mailboxes::mail_content::{MailContent, Placement};

const LOG_SOURCE: &str = "mail clock";
const LEASE_NAME: &str = "mail-clock";
const LEASE: Duration = Duration::from_mins(5);
const BETWEEN_LOOKS: Duration = Duration::from_secs(2);
const BEFORE_THE_NEXT_TRY: Duration = Duration::from_mins(1);
const LONGEST_SUBJECT: usize = 200;

pub struct MailClock {
    api: Arc<Api>,
    owner: String,
}

struct Sender {
    tenant: Tenant,
    mailbox: Mailbox,
    user_name: String,
}

impl MailClock {
    pub fn new(api: Arc<Api>) -> Self {
        Self { api, owner: format!("{LEASE_NAME}-{}", ids::compact(ids::new_id())) }
    }

    pub async fn run(&self) {
        let mut ticks = interval(BETWEEN_LOOKS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.run_once().await {
                let message = "snoozed and scheduled mail could not be looked after; it is tried again";
                self.api.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn run_once(&self) -> Result<usize> {
        let store = &self.api.storage.mail;
        if !self.api.mail_gate.is_open() || store.due_timers(self.api.clock.now()).await?.is_empty() {
            return Ok(0);
        }

        let mut done = 0;
        while self.is_in_charge().await? {
            let due = store.due_timers(self.api.clock.now()).await?;
            if due.is_empty() {
                break;
            }

            done += due.len();
            let (to_send, to_wake): (Vec<_>, Vec<_>) =
                due.into_iter().partition(|timer| timer.kind == MailTimerKind::Send);
            self.wake(&to_wake).await?;
            for timer in &to_send {
                self.send(timer).await?;
            }
        }

        self.api.storage.config.release_lease(LEASE_NAME, &self.owner).await?;
        Ok(done)
    }

    async fn wake(&self, timers: &[MailTimer]) -> Result<()> {
        let mut of_mailboxes: HashMap<Uuid, Vec<&MailTimer>> = HashMap::new();
        for timer in timers {
            of_mailboxes.entry(timer.mailbox_id).or_default().push(timer);
        }

        for (mailbox_id, timers) in of_mailboxes {
            self.wake_in(mailbox_id, &timers).await?;
        }

        Ok(())
    }

    async fn wake_in(&self, mailbox_id: Uuid, timers: &[&MailTimer]) -> Result<()> {
        let (store, now) = (&self.api.storage.mail, self.api.clock.now());
        let ids: Vec<Uuid> = timers.iter().map(|timer| timer.message_id).collect();
        let folders = store.folders(mailbox_id).await?;
        let of_role = |role| folders.iter().find(|folder| folder.role == role).map(|folder| folder.id);
        let (snoozed, inbox) = (of_role(MailFolderRole::Snoozed), of_role(MailFolderRole::Inbox));
        let messages = store.messages(mailbox_id, &ids).await?;
        let sleeping: Vec<&MailMessage> =
            messages.iter().filter(|message| Some(message.folder_id) == snoozed).collect();
        let mut latest: HashMap<Uuid, &MailMessage> = HashMap::new();
        for message in &sleeping {
            let newest = latest.entry(message.thread_id).or_insert(message);
            if (message.received_at, message.id) > (newest.received_at, newest.id) {
                *newest = message;
            }
        }

        for message in &sleeping {
            let timer = timers.iter().find(|timer| timer.message_id == message.id);
            let wanted = timer.and_then(|timer| timer.return_folder_id);
            let is_there = |id: &Uuid| Some(*id) != snoozed && folders.iter().any(|folder| folder.id == *id);
            let is_latest = latest.get(&message.thread_id).is_some_and(|newest| newest.id == message.id);
            let update = MailUpdate {
                clear: if is_latest { MailFlags::SEEN } else { MailFlags::NONE },
                move_to_folder_id: wanted.filter(is_there).or(inbox),
                received_at: is_latest.then_some(now),
                ..MailUpdate::default()
            };
            store.update(mailbox_id, &[message.id], update, now).await?;
        }

        store.delete_timers(mailbox_id, &ids, MailTimerKind::Snooze).await?;
        let newest = sleeping.iter().max_by_key(|message| (message.received_at, message.id));
        if let (Some(mailbox), Some(newest)) = (self.api.storage.config.mailbox(mailbox_id).await?, newest)
            && let Some(awake) = store.message(mailbox_id, newest.id).await?
        {
            self.api.deliveries.announce_again(&mailbox, &awake);
        }

        Ok(())
    }

    async fn send(&self, timer: &MailTimer) -> Result<()> {
        let store = &self.api.storage.mail;
        let folders = store.folders(timer.mailbox_id).await?;
        let draft = store.message(timer.mailbox_id, timer.message_id).await?.filter(|draft| {
            draft.flags.contains(MailFlags::DRAFT)
                && folders
                    .iter()
                    .any(|folder| folder.id == draft.folder_id && folder.role == MailFolderRole::Scheduled)
        });
        let mailbox = self.api.storage.config.mailbox(timer.mailbox_id).await?;
        let (Some(draft), Some(mailbox)) = (draft, mailbox) else {
            store.delete_timers(timer.mailbox_id, &[timer.message_id], MailTimerKind::Send).await?;
            return Ok(());
        };
        let sent = match self.sender_of(timer, mailbox.clone()).await? {
            Some(Sender { tenant, mailbox, user_name }) => {
                send_waiting_draft(&self.api, tenant, mailbox, draft.id, user_name).await
            }
            None => Err(ApiError::forbidden("The person who wrote it may not send from this mailbox any more.")),
        };
        match sent {
            Ok(()) => {
                store.delete_timers(timer.mailbox_id, &[timer.message_id], MailTimerKind::Send).await?;
                Ok(())
            }
            Err(error) if is_passing(&error) => {
                let next = MailTimer { due_at: self.api.clock.now() + BEFORE_THE_NEXT_TRY, ..*timer };
                self.api.log.write(LogLevel::Warning, LOG_SOURCE, "a scheduled message waits a minute more", None);
                Ok(store.set_timers(&[next]).await?)
            }
            Err(error) => self.give_back(&mailbox, &draft, &error).await,
        }
    }

    async fn sender_of(&self, timer: &MailTimer, mailbox: Mailbox) -> Result<Option<Sender>> {
        let config = &self.api.storage.config;
        let user = config.dashboard_user(timer.user_id).await?;
        let tenant = config.tenant(mailbox.tenant_id).await?;
        let permission = config.mailbox_permission(mailbox.id, timer.user_id).await?;
        let may_send = permission.is_some_and(|permission| permission.includes(MailboxPermission::Send))
            && mailbox.status == MailboxStatus::Active;
        let user = user.filter(|user| user.enabled && user.role != DashboardRole::Admin && may_send);
        let tenant = tenant.filter(|tenant| tenant.enabled);
        Ok(user.zip(tenant).map(|(user, tenant)| Sender { tenant, mailbox, user_name: user.user_name }))
    }

    async fn give_back(&self, mailbox: &Mailbox, draft: &MailMessage, error: &ApiError) -> Result<()> {
        take_back(&self.api, mailbox, draft.id).await.map_err(|error| ServerError::new(error.detail.into_owned()))?;
        let now = self.api.clock.now();
        let raw = self.notice(mailbox, draft, error).map_err(ServerError::of)?;
        let placement = Placement {
            destination: MailDestination::Role(MailFolderRole::Inbox),
            kind: MailMessageKind::Notice,
            flags: MailFlags::NONE,
            received_at: now,
        };
        let notice = NewMailMessage {
            duplicate_rule: MailDuplicateRule::SameIdInFolder,
            ..MailContent::read(raw.into()).for_mailbox(ids::new_id_at(now), mailbox, placement)
        };
        self.api.deliveries.deliver_notice(mailbox, notice).await?;
        Ok(())
    }

    fn notice(&self, mailbox: &Mailbox, draft: &MailMessage, error: &ApiError) -> std::result::Result<Vec<u8>, MimeError> {
        let settings = self.api.settings();
        let mut mail = MessageBuilder::new(MessageBuilderOptions {
            message_id_domain: settings.host_name.clone(),
            clock: Arc::clone(&self.api.clock),
            allow_utf8_headers: !mailbox.address.is_ascii(),
            ..MessageBuilderOptions::default()
        });
        let subject: String =
            draft.subject.as_deref().unwrap_or("(no subject)").chars().take(LONGEST_SUBJECT).collect();
        let sender = format!("mailer-daemon@{}", settings.host_name);
        mail.from = Some(MailAddress::create(Some("Mail Delivery System"), &sender)?);
        mail.to = vec![MailAddress::create(None, &mailbox.address)?];
        mail.subject = Some(format!("Not sent: {subject}"));
        let problems: Vec<String> = error.fields.iter().map(|field| field.message.to_string()).collect();
        let reason = if problems.is_empty() { error.detail.to_string() } else { problems.join(" ") };
        mail.text_body = Some(format!(
            "Your message \"{subject}\" was to be sent at a time you chose, but it could not be sent:\n\n{reason}\n\n\
             The message is back among your drafts.\n"
        ));
        mail.add_header("Auto-Submitted", "auto-generated")?;
        Ok(mail.build()?.content)
    }

    async fn is_in_charge(&self) -> Result<bool> {
        let now: OffsetDateTime = self.api.clock.now();
        Ok(self.api.storage.config.acquire_lease(LEASE_NAME, &self.owner, LEASE, now).await?.is_some())
    }
}

fn is_passing(error: &ApiError) -> bool {
    matches!(
        error.code,
        ErrorCode::NotReady | ErrorCode::QueryTooSlow | ErrorCode::RateLimited
    ) && error.extensions.get("reason").is_none()
}
