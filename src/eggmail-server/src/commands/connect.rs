use std::fs::OpenOptions;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::{Clock as _, SystemClock};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_core::{NullLog, hex, ids};
use eggmail_gateway::client::{GatewayClient, GatewayError, LinkState};
use eggmail_gateway::links::{LinkDetails, LinkRequest};
use eggmail_http_client::{HttpClient, Url};
use eggmail_storage::records::{
    AgentConnection, AgentRecipientRule, AgentSendMode, DashboardRole, DashboardUser, Domain, DomainStatus,
    GatewayConnection, Mailbox, MailboxMember, MailboxPermission, MailboxStatus, RelayRoute, Tenant,
};
use eggmail_storage::stores::config::ConfigStore;
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use super::agent_server::http_client;
use super::mail::printable;
use super::offline_storage::OfflineStorage;
use super::options::{take_only_argument, take_value};
use super::{Console, Exit, Outcome, Refusal, STOP_THE_SERVER, load_settings};
use crate::api::agents::oauth::clients::is_on_this_computer;
use crate::domains::names;
use crate::domains::records::RecordOptions;
use crate::error::ServerError;
use crate::gateway_connections::client_of;
use crate::security::api_keys::{self, KeyKind, NewApiKey};
use crate::security::dashboard_accounts::{NewAccount, generate_password};
use crate::serve;
use crate::settings::delivery::RelayTlsMode;
use crate::settings::layers::SettingInputs;
use crate::settings::machine_name;
use crate::startup::relay_route::DEFAULT_PRIORITY;

const USAGE: &str = "Usage: mta connect URL [--name NAME] [--tenant SLUG] [--agent-key-file FILE]
  Connects this server to the gateway at URL, which receives and sends mail for it, and starts it.
  The usual configuration options may follow, for example --Sqlite:DataDirectory=/data.";
const BETWEEN_QUESTIONS: Duration = Duration::from_secs(2);
const LONGEST_WAIT: Duration = Duration::from_mins(11);
const LONGEST_NAME: usize = 100;
const NAME_WITHOUT_HOST: &str = "EggMail";
const HOME_TENANT: (&str, &str) = ("Home", "home");
const NAME_OF_THE_AGENT: &str = "AI on this computer";
const MESSAGES_OF_THE_AGENT_PER_DAY: i64 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WantedConnection {
    pub server: String,
    pub name: String,
    pub tenant_slug: Option<String>,
    pub agent_key_file: Option<PathBuf>,
}

pub async fn run(mut inputs: SettingInputs, console: &mut Console<'_>) -> Outcome {
    let wanted = WantedConnection::take_from(&mut inputs.arguments)?;
    set_up(&inputs, &wanted, http_client()?, console).await?;
    serve::run(inputs, console).await
}

pub async fn set_up(
    inputs: &SettingInputs,
    wanted: &WantedConnection,
    http: HttpClient,
    console: &mut Console<'_>,
) -> Outcome<()> {
    let opened = OfflineStorage::open(load_settings(inputs)?, STOP_THE_SERVER).await?;
    let opened = opened.with_stored_settings(inputs).await?;
    let done = async { Home::open(&opened, wanted, http).await?.connect(console).await }.await;
    opened.storage.close().await;
    done
}

impl WantedConnection {
    pub fn take_from(arguments: &mut Vec<String>) -> Outcome<Self> {
        let name = take_value(arguments, "--name").map(|name| name.trim().to_owned());
        let tenant_slug = take_value(arguments, "--tenant");
        let agent_key_file = take_value(arguments, "--agent-key-file").map(PathBuf::from);
        let server = take_only_argument(arguments).ok_or_else(|| Refusal::usage(USAGE))?;
        let name = name.unwrap_or_else(machine_name);
        let name = if name.is_empty() { NAME_WITHOUT_HOST.to_owned() } else { name };
        Ok(Self {
            server: gateway_at(&server)?,
            name: name.chars().take(LONGEST_NAME).collect(),
            tenant_slug,
            agent_key_file,
        })
    }
}

pub(super) fn gateway_at(text: &str) -> Outcome<String> {
    let text = text.trim();
    let address = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
    let url = Url::parse(&address).ok().filter(|url| url.scheme() == "https" || is_on_this_computer(url));
    Ok(url.ok_or(GatewayError::InvalidServer)?.origin().ascii_serialization())
}

pub(super) async fn secrets_of(opened: &OfflineStorage) -> Outcome<Arc<dyn SecretProtector>> {
    serve::open_secrets(&opened.loaded.settings.secrets, &opened.storage, &SystemClock, &NullLog).await
}

struct Home<'a> {
    opened: &'a OfflineStorage,
    secrets: Arc<dyn SecretProtector>,
    http: HttpClient,
    wanted: &'a WantedConnection,
}

impl<'a> Home<'a> {
    async fn open(opened: &'a OfflineStorage, wanted: &'a WantedConnection, http: HttpClient) -> Outcome<Self> {
        Ok(Self { opened, secrets: secrets_of(opened).await?, http, wanted })
    }

    fn config(&self) -> &ConfigStore {
        &self.opened.storage.config
    }

    async fn connect(&self, console: &mut Console<'_>) -> Outcome<()> {
        self.check_key_file()?;
        let connections = self.config().gateway_connections().await?;
        let known = connections.into_iter().find(|connection| connection.url == self.wanted.server);
        let connection = match known {
            Some(known) if self.is_still_linked(&known, console).await? => known,
            Some(ended) => {
                self.config().delete_gateway_connection(ended.id).await?;
                self.link(console).await?
            }
            None => self.link(console).await?,
        };
        let mailbox = self.mailbox_of(&connection, console).await?;
        console.say(format_args!("This server receives and sends the mail of {}.", mailbox.address));
        if let Some(file) = &self.wanted.agent_key_file {
            self.let_an_agent_in(&mailbox, file, console).await?;
        }

        Ok(())
    }

    fn check_key_file(&self) -> Outcome<()> {
        let Some(file) = &self.wanted.agent_key_file else {
            return Ok(());
        };
        if !self.opened.loaded.settings.mcp.enabled {
            return Err(Refusal::usage("--agent-key-file needs Mcp:Enabled, which is false."));
        }

        if file.exists() {
            let message = format!("{} exists already. Name a new file for the agent key.", file.display());
            return Err(Refusal::usage(message));
        }

        Ok(())
    }

    async fn is_still_linked(&self, known: &GatewayConnection, console: &mut Console<'_>) -> Outcome<bool> {
        match client_of(known, &*self.secrets, self.http.clone())?.link().await {
            Ok(LinkState::Linked(details)) => {
                self.follow_moved_submission(known.id, &details).await?;
                Ok(true)
            }
            Ok(LinkState::Waiting) | Err(GatewayError::SecretRefused) => Ok(false),
            Err(error) => {
                console.say(format_args!("{error} This server goes on trying."));
                Ok(true)
            }
        }
    }

    async fn follow_moved_submission(&self, route_id: Uuid, details: &LinkDetails) -> Outcome<()> {
        let routes = self.config().relay_routes().await?;
        let has_moved = |route: &RelayRoute| {
            route.id == route_id && (&route.host, route.port) != (&details.submission_host, details.submission_port)
        };
        if let Some(route) = routes.into_iter().find(has_moved) {
            let moved = RelayRoute { host: details.submission_host.clone(), port: details.submission_port, ..route };
            self.config().upsert_relay_route(&moved).await?;
        }

        Ok(())
    }

    async fn link(&self, console: &mut Console<'_>) -> Outcome<GatewayConnection> {
        let tenant = self.tenant().await?;
        let secret = api_keys::generate(KeyKind::LinkedServer);
        let client = GatewayClient::new(self.http.clone(), &self.wanted.server, &secret.token)?;
        let details = self.approved_link(&client, &secret, console).await?;
        match self.save(&tenant, &secret, &details).await {
            Ok(connection) => Ok(connection),
            Err(refusal) => {
                if let Err(error) = client.unlink().await {
                    console.say(format_args!("{error} Remove this server there yourself."));
                }

                Err(refusal)
            }
        }
    }

    async fn tenant(&self) -> Outcome<Tenant> {
        let config = self.config();
        if let Some(slug) = &self.wanted.tenant_slug {
            let tenant = config.tenant_by_slug(slug).await?;
            return tenant.ok_or_else(|| Refusal::usage(format!("There is no tenant with the slug '{slug}'.")));
        }

        let mut tenants = config.tenants().await?;
        if tenants.len() > 1 {
            return Err(Refusal::usage("This server has several tenants. Name one with --tenant SLUG."));
        }

        if let Some(tenant) = tenants.pop() {
            return Ok(tenant);
        }

        let now = SystemClock.now();
        let (name, slug) = HOME_TENANT;
        let tenant = Tenant {
            id: ids::new_id_at(now),
            name: name.to_owned(),
            slug: slug.to_owned(),
            enabled: true,
            created_at: now,
            store_attachments: false,
            external_id: None,
            quota_bytes: None,
            policy_json: None,
            sending_address_id: None,
        };
        config.upsert_tenant(&tenant).await?;
        Ok(tenant)
    }

    async fn approved_link(
        &self,
        client: &GatewayClient,
        secret: &NewApiKey,
        console: &mut Console<'_>,
    ) -> Outcome<LinkDetails> {
        let request = LinkRequest { name: self.wanted.name.clone(), secret_digest: hex::encode(&secret.digest) };
        let requested = client.request_link(&request).await?;
        console.say(format_args!(
            "Open this page, sign in there and choose the address of this server:\n\n    {}\n\nCheck that the page \
             shows the code {}. Waiting for you...",
            printable(&requested.approval_url),
            printable(&requested.code)
        ));
        let deadline = Instant::now() + LONGEST_WAIT;
        while Instant::now() < deadline {
            sleep(BETWEEN_QUESTIONS).await;
            match client.link().await {
                Ok(LinkState::Linked(details)) => return Ok(details),
                Ok(LinkState::Waiting) | Err(GatewayError::Unreachable(_) | GatewayError::TooSlow) => {}
                Err(GatewayError::SecretRefused) => break,
                Err(error) => return Err(error.into()),
            }
        }

        let message = "The request was turned down, or nobody answered it in time. Run the command again.";
        Err(Refusal { exit: Exit::Refused, message: message.to_owned() })
    }

    async fn save(&self, tenant: &Tenant, secret: &NewApiKey, details: &LinkDetails) -> Outcome<GatewayConnection> {
        let domain_name = names::normalize(&details.domain).ok_or(GatewayError::NotUnderstood)?;
        let is_of_domain =
            |address: &&String| address.rsplit_once('@').is_some_and(|(_, domain)| domain == domain_name);
        let address = details.addresses.iter().find(is_of_domain).ok_or(GatewayError::NotUnderstood)?;
        let domain = self.connected_domain(tenant, &domain_name).await?;
        let protect = |purpose| self.secrets.protect(secret.token.as_bytes(), purpose).map_err(ServerError::from);
        let connection = GatewayConnection {
            id: details.id,
            url: self.wanted.server.clone(),
            name: self.wanted.name.clone(),
            secret_protected: protect(SecretPurpose::GatewaySecret)?,
            domain_id: domain.id,
            address: address.clone(),
            created_at: SystemClock.now(),
        };
        let relay_route = RelayRoute {
            id: details.id,
            name: format!("gateway-{domain_name}"),
            host: details.submission_host.clone(),
            port: details.submission_port,
            tls_mode: RelayTlsMode::Implicit.name().to_owned(),
            user_name: Some(ids::compact(details.id)),
            password_protected: Some(protect(SecretPurpose::RelayPassword)?),
            priority: DEFAULT_PRIORITY,
            enabled: true,
            domains: vec!["*".to_owned()],
            sending_domains: vec![domain_name],
        };
        self.config().add_gateway_connection(&connection, &domain, &relay_route).await?;
        Ok(connection)
    }

    async fn connected_domain(&self, tenant: &Tenant, name: &str) -> Outcome<Domain> {
        let now = SystemClock.now();
        let Some(known) = self.config().find_domain(name).await? else {
            let options = RecordOptions::of_settings(&self.opened.loaded.settings);
            return Ok(Domain {
                id: ids::new_id_at(now),
                tenant_id: tenant.id,
                name: name.to_owned(),
                status: DomainStatus::Verified,
                return_path_host: options.return_path_host(name),
                return_path_verified: false,
                created_at: now,
                last_checked_at: None,
                next_check_at: None,
                consecutive_failures: 0,
                temporary_failure_since: None,
                sending_paused: false,
                last_error: None,
            });
        };
        if known.tenant_id != tenant.id {
            return Err(Refusal::failed(format!("{name} belongs to another tenant of this server.")));
        }

        if let Some(other) = self.config().gateway_connection_of_domain(known.id).await? {
            let message = format!("The mail of {name} comes from {} already. Disconnect that first.", other.url);
            return Err(Refusal::failed(message));
        }

        Ok(Domain {
            status: DomainStatus::Verified,
            next_check_at: None,
            consecutive_failures: 0,
            temporary_failure_since: None,
            sending_paused: false,
            last_error: None,
            ..known
        })
    }

    async fn mailbox_of(&self, connection: &GatewayConnection, console: &mut Console<'_>) -> Outcome<Mailbox> {
        let config = self.config();
        if let Some(mailbox) = config.mailbox_by_address(&connection.address).await? {
            return Ok(mailbox);
        }

        let missing = || Refusal::failed("The domain of the gateway is gone.");
        let domain = config.domain(connection.domain_id).await?.ok_or_else(missing)?;
        let owner = self.owner_of(&connection.address, domain.tenant_id, console).await?;
        let now = SystemClock.now();
        let mailbox = Mailbox {
            id: ids::new_id_at(now),
            tenant_id: domain.tenant_id,
            domain_id: domain.id,
            address: connection.address.clone(),
            display_name: String::new(),
            status: MailboxStatus::Active,
            quota_bytes: None,
            daily_send_limit: None,
            external_id: None,
            created_at: now,
            deleted_at: None,
        };
        let member = MailboxMember {
            mailbox_id: mailbox.id,
            user_id: owner.id,
            permission: MailboxPermission::Manage,
            created_at: now,
        };
        config.add_mailbox(&mailbox, &[], &[member]).await?;
        Ok(mailbox)
    }

    async fn owner_of(&self, address: &str, tenant_id: Uuid, console: &mut Console<'_>) -> Outcome<DashboardUser> {
        if let Some(user) = self.config().find_dashboard_user(address).await? {
            return if user.tenant_id == Some(tenant_id) {
                Ok(user)
            } else {
                Err(Refusal::failed(format!("The user name {address} belongs to somebody else on this server.")))
            };
        }

        let password = generate_password();
        let account = NewAccount {
            role: DashboardRole::Tenant,
            tenant_id: Some(tenant_id),
            must_change_password: true,
            ..NewAccount::administrator(address, &password)
        };
        let user = account.create(self.config(), &SystemClock).await?;
        console.say(format_args!(
            "\nRead the mail at {}/mail/\n    user name: {address}\n    password:  {password}\nThe password is shown \
             only this once. You choose your own at the first sign-in.\n",
            self.own_address()
        ));
        Ok(user)
    }

    async fn let_an_agent_in(&self, mailbox: &Mailbox, file: &Path, console: &mut Console<'_>) -> Outcome<()> {
        let members = self.config().mailbox_members(mailbox.id).await?;
        let owner = members.iter().find(|member| member.permission == MailboxPermission::Manage);
        let nobody = || Refusal::failed(format!("Nobody manages the mailbox {}.", mailbox.address));
        let key = api_keys::generate(KeyKind::Agent);
        let now = SystemClock.now();
        let agent = AgentConnection {
            id: ids::new_id_at(now),
            user_id: owner.ok_or_else(nobody)?.user_id,
            name: NAME_OF_THE_AGENT.to_owned(),
            mailbox_ids: vec![mailbox.id],
            can_draft: true,
            can_organize: true,
            send_mode: AgentSendMode::Direct,
            recipient_rule: AgentRecipientRule::Anyone,
            recipients: Vec::new(),
            daily_send_limit: MESSAGES_OF_THE_AGENT_PER_DAY,
            client_id: None,
            key_hash: Some(key.digest),
            refresh_token_hash: None,
            previous_refresh_token_hash: None,
            refresh_token_rotated_at: None,
            refresh_secret: None,
            send_day: 0,
            send_count: 0,
            created_at: now,
            last_used_at: None,
            revoked_at: None,
        };
        let shown = file.display();
        let not_written = |error| Refusal::failed(format!("The agent key could not be written to {shown}: {error}."));
        write_private(file, &key.token).map_err(not_written)?;
        self.config().upsert_agent_connection(&agent).await?;
        console.say(format_args!(
            "The key for your AI is in {shown}. It may send {MESSAGES_OF_THE_AGENT_PER_DAY} messages a day. Give it \
             this command:\n    mta mcp --server {} --key-file {shown}",
            self.own_address()
        ));
        Ok(())
    }

    fn own_address(&self) -> String {
        let dashboard = &self.opened.loaded.settings.dashboard;
        dashboard.public_origin().unwrap_or_else(|| format!("http://localhost:{}", dashboard.http_port))
    }
}

fn write_private(file: &Path, content: &str) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(file)?;
    writeln!(file, "{content}")?;
    file.sync_all()
}

#[cfg(test)]
mod tests;
