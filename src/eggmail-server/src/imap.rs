mod conversion;
mod mailbox;

pub use mailbox::{MailboxChanges, OpenMailbox};

use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_imap_server::{ImapOptions, ImapServer, ImapService, SignInRefusal};
use eggmail_smtp_protocol::PlainCredentials;
use eggmail_smtp_server::MailGate;
use eggmail_storage::Storage;
use rustls::server::ResolvesServerCert;

use crate::error::{Result, ServerError};
use crate::mailboxes::mail_writer::MailWriter;
use crate::mailboxes::quotas::MailboxQuotas;
use crate::mailboxes::spam_lessons::SpamLessons;
use crate::mailboxes::watch::MailWatch;
use crate::security::app_passwords::AppPasswords;
use crate::security::auth_throttle::{AuthThrottle, mail_account_key};
use crate::settings::Settings;
use crate::stored_bodies::StoredBodies;

const LOG_SOURCE: &str = "imap";

#[derive(Clone)]
pub struct MailAccessServices {
    pub storage: Arc<Storage>,
    pub app_passwords: AppPasswords,
    pub throttle: Arc<AuthThrottle>,
    pub writer: MailWriter,
    pub bodies: StoredBodies,
    pub watch: Arc<MailWatch>,
    pub spam_lessons: SpamLessons,
    pub quotas: MailboxQuotas,
    pub mail_gate: MailGate,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
}

pub struct MailAccess(Arc<MailAccessServices>);

impl MailAccess {
    pub fn new(services: MailAccessServices) -> Self {
        Self(Arc::new(services))
    }
}

impl ImapService for MailAccess {
    type Mailbox = OpenMailbox;

    async fn sign_in(&self, client: IpAddr, credentials: PlainCredentials) -> Result<OpenMailbox, SignInRefusal> {
        let services = &self.0;
        let key = mail_account_key(client, &credentials.user_name);
        let check = services.throttle.check(&[&key]).await;
        if check.is_locked_out() {
            return Err(SignInRefusal::TooManyAttempts);
        }

        match services.app_passwords.account_of(&credentials.user_name, &credentials.password).await {
            Ok(Some(account)) => {
                services.throttle.record_success(&check, &[&key]).await;
                Ok(OpenMailbox::new(Arc::clone(services), account))
            }
            Ok(None) => {
                services.throttle.record_failure(&[&key]).await;
                Err(SignInRefusal::WrongCredentials)
            }
            Err(error) => {
                services.log.write(LogLevel::Error, LOG_SOURCE, "an app password could not be checked", Some(&error));
                Err(SignInRefusal::Unavailable)
            }
        }
    }
}

pub fn start(
    settings: &Settings,
    certificates: Arc<dyn ResolvesServerCert>,
    services: MailAccessServices,
) -> Result<Option<ImapServer>> {
    let imap = &settings.imap;
    if !imap.enabled {
        return Ok(None);
    }

    let options = ImapOptions {
        host_name: settings.host_name.clone(),
        address: imap.bind_address,
        max_connections: imap.max_connections,
        max_connections_per_network: imap.max_connections_per_network,
        max_memory: imap.max_memory,
        max_memory_per_network: imap.max_memory_per_network,
        max_message_size: settings.smtp.max_message_size,
        inactivity_timeout: imap.inactivity_timeout,
        proxy_networks: imap.trusted_proxies.clone(),
        ..ImapOptions::new(imap.port, certificates)
    };
    let (clock, log) = (Arc::clone(&services.clock), Arc::clone(&services.log));
    ImapServer::start(options, MailAccess::new(services), clock, log).map(Some).map_err(ServerError::of)
}
