use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::IpNetwork;
use eggmail_http_client::{HostResolver, Reach};
use eggmail_import::{Credentials, ImapSecurity, ImapServer, ImapSource, ImapSourceOptions};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::{ClientConfig, RootCertStore};
use serde::{Deserialize, Serialize};
use tokio::time::timeout;

use super::microsoft::MicrosoftSignIn;
use super::problem::{Halt, ImportProblem};
use super::progress::ServerAddress;
use crate::error::{Result, ServerError};
use crate::oidc::OidcError;

pub const IMAPS_PORT: u16 = 993;
pub const IMAP_PORT: u16 = 143;
const TIME_TO_RESOLVE: Duration = Duration::from_secs(10);
const TIME_TO_CHECK: Duration = Duration::from_secs(45);
const TIME_TO_ANSWER: Duration = Duration::from_mins(2);

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailAccount {
    Password { server: ServerAddress, password: String },
    Microsoft { user_name: String, refresh_token: String },
}

pub struct Connector {
    pub resolver: Arc<dyn HostResolver>,
    pub allowed_networks: Arc<[IpNetwork]>,
    pub microsoft: Option<MicrosoftSignIn>,
    pub options: ImapSourceOptions,
}

struct Door<'a> {
    host: &'a str,
    port: u16,
    security: ImapSecurity,
}

pub fn options(trusted_roots: Arc<RootCertStore>, max_message_bytes: u64) -> Result<ImapSourceOptions> {
    let tls = ClientConfig::builder_with_provider(Arc::new(default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(ServerError::of)?
        .with_root_certificates(trusted_roots)
        .with_no_client_auth();
    Ok(ImapSourceOptions { tls: Arc::new(tls), max_message_bytes, time_limit: TIME_TO_ANSWER })
}

impl Connector {
    pub async fn check(&self, account: &MailAccount) -> Result<(), Halt> {
        let check = async {
            self.open(account).await?.sign_out().await;
            Ok::<_, Halt>(())
        };
        timeout(TIME_TO_CHECK, check).await.unwrap_or_else(|_| Err(ImportProblem::Unreachable.into()))
    }

    pub async fn open(&self, account: &MailAccount) -> Result<ImapSource, Halt> {
        match account {
            MailAccount::Password { server, password } => {
                let security = if server.starts_unencrypted { ImapSecurity::StartTls } else { ImapSecurity::Tls };
                let mut source = self.enter(Door { host: &server.host, port: server.port, security }).await?;
                source.sign_in(Credentials::Password { user_name: &server.user_name, password }).await?;
                Ok(source)
            }
            MailAccount::Microsoft { user_name, refresh_token } => {
                let microsoft = self.microsoft.as_ref().ok_or(ImportProblem::SignInRefused)?;
                let token = microsoft.access_token(refresh_token).await.map_err(halt_of)?;
                let endpoints = microsoft.endpoints();
                let door =
                    Door { host: &endpoints.mail_host, port: endpoints.mail_port, security: ImapSecurity::Tls };
                let mut source = self.enter(door).await?;
                source.sign_in(Credentials::AccessToken { user_name, token: &token }).await?;
                Ok(source)
            }
        }
    }

    async fn enter(&self, door: Door<'_>) -> Result<ImapSource, Halt> {
        let addresses = self.addresses_of(&door).await?;
        let server = ImapServer { name: door.host, addresses: &addresses, security: door.security };
        Ok(ImapSource::connect(server, &self.options).await?)
    }

    async fn addresses_of(&self, door: &Door<'_>) -> Result<Vec<SocketAddr>, Halt> {
        let found = timeout(TIME_TO_RESOLVE, self.resolver.resolve(door.host)).await;
        let found = found.ok().and_then(|found| found.ok()).filter(|found| !found.is_empty());
        let found = found.ok_or(ImportProblem::Unreachable)?;
        let allowed: Vec<_> = found
            .into_iter()
            .filter(|address| self.may_reach(*address, door.port))
            .map(|address| SocketAddr::new(address, door.port))
            .collect();
        if allowed.is_empty() { Err(ImportProblem::AddressRefused.into()) } else { Ok(allowed) }
    }

    fn may_reach(&self, address: IpAddr, port: u16) -> bool {
        let is_mail_port = port == IMAPS_PORT || port == IMAP_PORT;
        (is_mail_port && Reach::public().includes(address))
            || self.allowed_networks.iter().any(|network| network.contains(address))
    }
}

fn halt_of(error: OidcError) -> Halt {
    let problem = match error {
        OidcError::Unavailable(_) => ImportProblem::Unreachable,
        OidcError::Refused(_) => ImportProblem::SignInRefused,
    };
    Halt::Problem { problem, cause: Some(Box::new(error)) }
}
