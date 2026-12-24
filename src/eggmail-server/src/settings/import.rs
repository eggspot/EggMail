use eggmail_core::IpNetwork;

use super::Settings;
use super::problems::Problems;
use super::reader::SettingsReader;
use super::secret_source::SecretSource;

const MOST_AT_ONCE: usize = 20;
const LONGEST_TENANT: usize = 100;

#[derive(Clone)]
pub struct ImportSettings {
    pub enabled: bool,
    pub max_concurrent: usize,
    pub allowed_networks: Vec<IpNetwork>,
    pub microsoft: MicrosoftImportSettings,
}

#[derive(Clone)]
pub struct MicrosoftImportSettings {
    pub client_id: Option<String>,
    pub client_secret: SecretSource,
    pub tenant: String,
}

impl ImportSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            enabled: reader.value("Import:Enabled", true),
            max_concurrent: reader.value("Import:MaxConcurrent", 2),
            allowed_networks: reader.values("Import:AllowedNetworks"),
            microsoft: MicrosoftImportSettings {
                client_id: reader.optional("Import:Microsoft:ClientId"),
                client_secret: SecretSource::read(reader, "Import:Microsoft:ClientSecret"),
                tenant: reader.value("Import:Microsoft:Tenant", "common".to_owned()),
            },
        }
    }

    pub(super) fn check(&self, settings: &Settings, problems: &mut Problems) {
        problems.add_unless(
            (1..=MOST_AT_ONCE).contains(&self.max_concurrent),
            format!("Import:MaxConcurrent must be between 1 and {MOST_AT_ONCE}."),
        );
        let MicrosoftImportSettings { client_id, client_secret, tenant } = &self.microsoft;
        problems.add_unless(
            is_tenant(tenant),
            "Import:Microsoft:Tenant must be 'common', 'organizations', 'consumers', a tenant id or a domain name.",
        );
        if client_id.is_none() {
            problems.add_unless(
                !client_secret.is_set(),
                "Import:Microsoft:ClientId is required when Import:Microsoft:ClientSecret is set.",
            );
            return;
        }

        problems.add_unless(
            client_secret.is_set() && !client_secret.is_set_twice(),
            "Set either Import:Microsoft:ClientSecret or Import:Microsoft:ClientSecretFile.",
        );
        problems.add_unless(
            settings.dashboard.public_url.is_some(),
            "Dashboard:PublicUrl is required when Import:Microsoft:ClientId is set: Microsoft sends people back to it.",
        );
    }
}

fn is_tenant(text: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.';
    (1..=LONGEST_TENANT).contains(&text.len())
        && text.bytes().all(is_allowed)
        && text.bytes().any(|byte| byte.is_ascii_alphanumeric())
}
