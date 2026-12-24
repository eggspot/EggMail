pub mod api;
pub mod dashboard;
pub mod delivery;
pub mod dns;
pub mod domains;
pub mod gateway;
pub mod imap;
pub mod import;
pub mod inbound;
pub mod layers;
pub mod mail;
pub mod mail_clients;
pub mod mcp;
pub mod object_storage;
pub mod observability;
pub mod oidc;
pub mod platform;
pub mod problems;
pub mod reader;
pub mod secret_source;
pub mod secrets;
pub mod simple_variables;
pub mod smtp;
pub mod spam_filter;
pub mod storage;
pub mod stored;
pub mod tls;
pub mod values;
pub mod virus_scan;

use std::collections::BTreeSet;

use eggmail_storage::StorageOptions;

use api::ApiSettings;
use dashboard::{DashboardSettings, FirstAdministratorSettings};
use delivery::{DeliverySettings, SendingSettings, WebhookSettings};
use dns::DnsSettings;
use domains::DomainsSettings;
use gateway::GatewaySettings;
use imap::ImapSettings;
use import::ImportSettings;
use inbound::InboundSettings;
use layers::{HOST_NAME_KEY, SettingInputs, SettingLayers, SettingSource};
use mail::MailSettings;
use mail_clients::MailClientSettings;
use mcp::McpSettings;
use object_storage::ObjectStorageSettings;
use observability::ObservabilitySettings;
use oidc::OidcSettings;
use platform::PlatformSettings;
use problems::Problems;
use reader::SettingsReader;
use secrets::SecretsSettings;
use smtp::SmtpSettings;
use spam_filter::SpamFilterSettings;
use storage::{BackupSettings, SwitchSettings};
use tls::{AcmeSettings, TlsSettings};
use virus_scan::VirusScanSettings;

#[derive(Clone)]
pub struct Settings {
    pub host_name: String,
    pub smtp: SmtpSettings,
    pub imap: ImapSettings,
    pub storage: StorageOptions,
    pub object_storage: ObjectStorageSettings,
    pub mail: MailSettings,
    pub mail_clients: MailClientSettings,
    pub mcp: McpSettings,
    pub import: ImportSettings,
    pub gateway: GatewaySettings,
    pub dns: DnsSettings,
    pub backup: BackupSettings,
    pub switch: SwitchSettings,
    pub sending: SendingSettings,
    pub delivery: DeliverySettings,
    pub webhooks: WebhookSettings,
    pub platform: PlatformSettings,
    pub inbound: InboundSettings,
    pub spam_filter: SpamFilterSettings,
    pub virus_scan: VirusScanSettings,
    pub dashboard: DashboardSettings,
    pub first_administrator: FirstAdministratorSettings,
    pub oidc: OidcSettings,
    pub api: ApiSettings,
    pub domains: DomainsSettings,
    pub tls: TlsSettings,
    pub acme: AcmeSettings,
    pub secrets: SecretsSettings,
    pub observability: ObservabilitySettings,
}

impl Settings {
    pub fn read(reader: &SettingsReader<'_>) -> Self {
        let host_name = reader.value(HOST_NAME_KEY, machine_name());
        Self {
            smtp: SmtpSettings::read(reader),
            imap: ImapSettings::read(reader),
            storage: storage::read_storage(reader),
            object_storage: ObjectStorageSettings::read(reader),
            mail: MailSettings::read(reader),
            mail_clients: MailClientSettings::read(reader),
            mcp: McpSettings::read(reader),
            import: ImportSettings::read(reader),
            gateway: GatewaySettings::read(reader),
            dns: DnsSettings::read(reader),
            backup: BackupSettings::read(reader),
            switch: SwitchSettings::read(reader),
            sending: SendingSettings::read(reader),
            delivery: DeliverySettings::read(reader),
            webhooks: WebhookSettings::read(reader),
            platform: PlatformSettings::read(reader),
            inbound: InboundSettings::read(reader),
            spam_filter: SpamFilterSettings::read(reader),
            virus_scan: VirusScanSettings::read(reader),
            dashboard: DashboardSettings::read(reader),
            first_administrator: FirstAdministratorSettings::read(reader),
            oidc: OidcSettings::read(reader),
            api: ApiSettings::read(reader),
            domains: DomainsSettings::read(reader),
            tls: TlsSettings::read(reader),
            acme: AcmeSettings::read(reader, &host_name),
            secrets: SecretsSettings::read(reader),
            observability: ObservabilitySettings::read(reader),
            host_name,
        }
    }

    pub fn greeting_name(&self) -> &str {
        self.delivery.helo_name.as_deref().unwrap_or(&self.host_name)
    }

    fn check(&self, problems: &mut Problems) {
        self.smtp.check(problems);
        self.imap.check(self, problems);
        storage::check_storage(&self.storage, problems);
        self.object_storage.check(problems);
        self.mail.check(problems);
        self.mail_clients.check(problems);
        self.import.check(self, problems);
        self.gateway.check(self, problems);
        self.dns.check(problems);
        self.backup.check(problems);
        self.switch.check(problems);
        self.delivery.check(problems);
        self.webhooks.check(problems);
        self.platform.check(problems);
        self.inbound.check(self, problems);
        self.spam_filter.check(problems);
        self.virus_scan.check(problems);
        self.dashboard.check(problems);
        self.oidc.check(self, problems);
        self.api.check(&self.dashboard, problems);
        self.domains.check(&self.host_name, problems);
        self.tls.check(problems);
        self.acme.check(self, problems);
        self.secrets.check(self.inbound.srs_max_age_days, problems);
        self.observability.check(problems);
    }
}

#[derive(Clone)]
pub struct LoadedSettings {
    pub settings: Box<Settings>,
    pub problems: Vec<String>,
    pub layers: SettingLayers,
    locked_keys: BTreeSet<String>,
}

impl LoadedSettings {
    pub fn load(inputs: &SettingInputs) -> Self {
        Self::of_layers(SettingLayers::build(inputs))
    }

    pub fn of_layers(layers: SettingLayers) -> Self {
        let reader = SettingsReader::new(&layers);
        let settings = Box::new(Settings::read(&reader));
        let mut problems = reader.finish();
        if problems.is_empty() {
            settings.check(&mut problems);
        }

        for problem in layers.problems() {
            problems.add(problem);
        }

        let names_an_authority = |source: SettingSource, has_directory: bool| {
            source == SettingSource::SimpleVariables && has_directory && !settings.acme.enabled
        };
        problems.add_unless(
            !layers.iter().any(|layer| names_an_authority(layer.source(), layer.value("Acme:Directory").is_some())),
            "EGGMAIL_ACME_STAGING / EGGMAIL_ACME_DIRECTORY only choose the CA; ACME stays off until both \
             EGGMAIL_HOSTNAME and EGGMAIL_ACME_EMAIL are set (or Acme:Enabled is true). Set them, or remove the CA \
             variable.",
        );
        let of_the_deployment = layers.iter().filter(|layer| layer.source() != SettingSource::StoredSettings);
        let locked_keys = of_the_deployment.flat_map(|layer| layer.keys()).map(str::to_ascii_lowercase).collect();
        Self { settings, problems: problems.into_vec(), layers, locked_keys }
    }

    pub fn is_valid(&self) -> bool {
        self.problems.is_empty()
    }

    pub fn is_locked(&self, key: &str) -> bool {
        self.locked_keys.contains(&key.to_ascii_lowercase())
    }
}

pub fn machine_name() -> String {
    gethostname::gethostname().to_string_lossy().trim().to_lowercase()
}
