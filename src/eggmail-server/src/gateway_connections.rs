use std::error::Error;
use std::fmt;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::futures::join_all;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_core::{AbortSignal, BoxFuture, ids};
use eggmail_gateway::client::{GatewayClient, GatewayError, HandedOver};
use eggmail_gateway::held_mail::HeldMail;
use eggmail_gateway::links::HandlingReport;
use eggmail_http_client::HttpClient;
use eggmail_smtp_server::MailGate;
use eggmail_storage::records::{GatewayConnection, Mailbox, MailboxStatus};
use eggmail_storage::{Storage, StorageError};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use crate::error::{Result, ServerError};
use crate::mailboxes::delivery::{ArrivedEnvelope, ArrivedMail, MailboxDelivery};
use crate::mailboxes::mail_content::MailContent;
use crate::mailboxes::own_addresses::with_and_without_tag;

const LOG_SOURCE: &str = "gateway connection";
const LEASE: Duration = Duration::from_mins(2);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const SHORTEST_HONEST_WAIT: Duration = Duration::from_secs(1);
const BETWEEN_LOOKS: Duration = Duration::from_secs(5);
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LONGEST_PAUSE: Duration = Duration::from_mins(1);
const PAUSE_WHEN_TURNED_AWAY: Duration = Duration::from_mins(5);
const ROOM_FOR_THE_ENVELOPE: usize = 64 * 1024;

pub struct GatewayConnectionServices {
    pub storage: Arc<Storage>,
    pub secrets: Arc<dyn SecretProtector>,
    pub mailboxes: MailboxDelivery,
    pub http: HttpClient,
    pub mail_gate: MailGate,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub max_message_bytes: u64,
}

pub struct GatewayConnections {
    services: GatewayConnectionServices,
    owner: String,
}

struct Followed {
    connection: GatewayConnection,
    lease_name: String,
    announced_addresses: Option<Vec<String>>,
    is_connected: bool,
    failures: u32,
}

#[derive(Debug)]
enum Trouble {
    AtTheGateway(GatewayError),
    Here(ServerError),
}

impl From<GatewayError> for Trouble {
    fn from(error: GatewayError) -> Self {
        Self::AtTheGateway(error)
    }
}

impl From<ServerError> for Trouble {
    fn from(error: ServerError) -> Self {
        Self::Here(error)
    }
}

impl From<StorageError> for Trouble {
    fn from(error: StorageError) -> Self {
        Self::Here(error.into())
    }
}

impl fmt::Display for Trouble {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AtTheGateway(error) => error.fmt(f),
            Self::Here(error) => error.fmt(f),
        }
    }
}

impl Error for Trouble {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::AtTheGateway(error) => error.source(),
            Self::Here(error) => error.source(),
        }
    }
}

impl GatewayConnections {
    pub fn new(services: GatewayConnectionServices) -> Self {
        Self { services, owner: ids::compact(ids::new_id()) }
    }

    pub async fn run(&self, stop: AbortSignal) {
        let connections = stop.unless_requested(self.connections()).await.unwrap_or_default();
        let follow = |connection| Box::pin(self.follow(connection, stop.clone())) as BoxFuture<'_, ()>;
        join_all(connections.into_iter().map(follow)).await;
        stop.requested().await;
    }

    async fn connections(&self) -> Vec<GatewayConnection> {
        loop {
            match self.services.storage.config.gateway_connections().await {
                Ok(connections) => return connections,
                Err(error) => {
                    self.log(LogLevel::Error, "the gateways of this server cannot be read", Some(&error));
                    sleep(BETWEEN_LOOKS).await;
                }
            }
        }
    }

    async fn follow(&self, connection: GatewayConnection, stop: AbortSignal) {
        let lease_name = format!("gateway-connection:{}", ids::compact(connection.id));
        let mut followed =
            Followed { connection, lease_name, announced_addresses: None, is_connected: false, failures: 0 };
        while let Some(ControlFlow::Continue(pause)) = Box::pin(stop.unless_requested(self.work(&mut followed))).await {
            if stop.unless_requested(sleep(pause)).await.is_none() {
                break;
            }
        }

        let config = &self.services.storage.config;
        if let Err(error) = config.release_lease(&followed.lease_name, &self.owner).await {
            self.log(LogLevel::Warning, "a gateway could not be handed over at the stop", Some(&error));
        }
    }

    async fn work(&self, followed: &mut Followed) -> ControlFlow<(), Duration> {
        match self.work_once(followed).await {
            Ok(next) => next,
            Err(trouble) => {
                followed.is_connected = false;
                followed.failures = followed.failures.saturating_add(1);
                if followed.failures.is_power_of_two() {
                    let message = format!("no mail comes from {}; it is tried again", followed.connection.url);
                    self.log(LogLevel::Warning, &message, Some(&trouble));
                }

                ControlFlow::Continue(pause_after(&trouble, followed.failures))
            }
        }
    }

    async fn work_once(&self, followed: &mut Followed) -> Result<ControlFlow<(), Duration>, Trouble> {
        let GatewayConnectionServices { storage, mail_gate, clock, .. } = &self.services;
        let config = &storage.config;
        if !mail_gate.is_open()
            || config.acquire_lease(&followed.lease_name, &self.owner, LEASE, clock.now()).await?.is_none()
        {
            return Ok(ControlFlow::Continue(BETWEEN_LOOKS));
        }

        let known = &followed.connection;
        let current = config.gateway_connection_of_domain(known.domain_id).await?;
        let Some(current) = current.filter(|current| current.id == known.id) else {
            let message = format!("this server is no longer connected to {}", known.url);
            self.log(LogLevel::Information, &message, None);
            return Ok(ControlFlow::Break(()));
        };
        let client = client_of(&current, &*self.services.secrets, self.services.http.clone())?;
        self.announce_addresses(&client, followed).await?;
        let asked_at = Instant::now();
        let handed_over = client.next_mail(LONGEST_WAIT, self.longest_answer()).await?;
        if !followed.is_connected {
            let message = format!("connected to {}: mail for {} comes from there", current.url, current.address);
            self.log(LogLevel::Information, &message, None);
        }

        followed.is_connected = true;
        followed.failures = 0;
        let Some(handed_over) = handed_over else {
            let is_turned_away = asked_at.elapsed() < SHORTEST_HONEST_WAIT;
            return Ok(ControlFlow::Continue(if is_turned_away { BETWEEN_LOOKS } else { Duration::ZERO }));
        };
        let message_id = handed_over.mail.envelope.id;
        let report = self.handle(&current, handed_over).await;
        client.report(message_id, &report).await?;
        Ok(ControlFlow::Continue(Duration::ZERO))
    }

    async fn announce_addresses(&self, client: &GatewayClient, followed: &mut Followed) -> Result<(), Trouble> {
        let domain_id = followed.connection.domain_id;
        let addresses = self.services.storage.config.mailbox_addresses_of_domain(domain_id).await?;
        if followed.announced_addresses.as_ref() == Some(&addresses) {
            return Ok(());
        }

        match client.set_addresses(addresses.clone()).await {
            Ok(held) if held.taken.is_empty() => {}
            Ok(held) => {
                let taken = held.taken.join(", ");
                let message = format!("{} receives mail for these addresses itself: {taken}", followed.connection.url);
                self.log(LogLevel::Warning, &message, None);
            }
            Err(error @ GatewayError::Refused(_)) => {
                let message = format!("{} did not take the addresses of this server", followed.connection.url);
                self.log(LogLevel::Warning, &message, Some(&error));
            }
            Err(error) => return Err(error.into()),
        }

        followed.announced_addresses = Some(addresses);
        Ok(())
    }

    async fn handle(&self, connection: &GatewayConnection, handed_over: HandedOver) -> HandlingReport {
        if !handed_over.is_complete {
            return HandlingReport::undeliverable("The message is larger than this server accepts.");
        }

        let message_id = handed_over.mail.envelope.id;
        match self.store(connection, handed_over.mail).await {
            Ok(report) => report,
            Err(error) => {
                let message = format!("message {} could not be stored; it comes again", ids::compact(message_id));
                self.log(LogLevel::Error, &message, Some(&error));
                HandlingReport::later("The server could not store the message.")
            }
        }
    }

    async fn store(&self, connection: &GatewayConnection, mail: HeldMail) -> Result<HandlingReport> {
        let HeldMail { envelope, raw } = mail;
        let Some(mailbox) = self.mailbox_of(&envelope.recipient, connection.domain_id).await? else {
            return Ok(HandlingReport::undeliverable("No mailbox has this address."));
        };
        if mailbox.status != MailboxStatus::Active {
            return Ok(HandlingReport::later("The mailbox is suspended."));
        }

        let mailboxes = &self.services.mailboxes;
        if !mailboxes.has_room_for(&mailbox, raw.len() as u64).await? {
            return Ok(HandlingReport::later("The mailbox is full."));
        }

        let arrived = ArrivedMail {
            content: MailContent::read(raw),
            received_at: envelope.received_at,
            is_spam: envelope.is_spam,
            verdict_json: envelope.verdict.map(|verdict| verdict.to_string()),
            envelope: ArrivedEnvelope::unknown(envelope.sender),
        };
        mailboxes.deliver_once(&arrived, &mailbox, envelope.id).await?;
        Ok(HandlingReport::stored())
    }

    async fn mailbox_of(&self, recipient: &str, domain_id: Uuid) -> Result<Option<Mailbox>> {
        let Some((local_part, domain)) = recipient.rsplit_once('@') else {
            return Ok(None);
        };
        for name in with_and_without_tag(local_part) {
            let mailbox = self.services.storage.config.mailbox_by_address(&format!("{name}@{domain}")).await?;
            let is_ours =
                |mailbox: &Mailbox| mailbox.domain_id == domain_id && mailbox.status != MailboxStatus::Deleted;
            if let Some(mailbox) = mailbox.filter(is_ours) {
                return Ok(Some(mailbox));
            }
        }

        Ok(None)
    }

    fn longest_answer(&self) -> usize {
        let longest_message = usize::try_from(self.services.max_message_bytes).unwrap_or(usize::MAX);
        longest_message.saturating_add(ROOM_FOR_THE_ENVELOPE)
    }

    fn log(&self, level: LogLevel, message: &str, error: Option<&(dyn Error + 'static)>) {
        self.services.log.write(level, LOG_SOURCE, message, error);
    }
}

pub(crate) fn client_of(
    connection: &GatewayConnection,
    secrets: &dyn SecretProtector,
    http: HttpClient,
) -> Result<GatewayClient> {
    let secret = secrets.unprotect(&connection.secret_protected, SecretPurpose::GatewaySecret)?;
    let secret = String::from_utf8(secret).map_err(|_| ServerError::of(GatewayError::InvalidSecret))?;
    GatewayClient::new(http, &connection.url, &secret).map_err(ServerError::of)
}

fn pause_after(trouble: &Trouble, failures: u32) -> Duration {
    if let Trouble::AtTheGateway(GatewayError::SecretRefused | GatewayError::NoGatewayThere) = trouble {
        return PAUSE_WHEN_TURNED_AWAY;
    }

    FIRST_PAUSE.saturating_mul(2_u32.saturating_pow(failures.saturating_sub(1))).min(LONGEST_PAUSE)
}
