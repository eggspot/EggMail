use eggmail_http_client::Url;
use url::Host;

use super::Settings;
use super::problems::Problems;
use super::reader::SettingsReader;
use super::secret_source::SecretSource;
use super::tls::web_url;
use crate::api::text::is_name;

const LONGEST_PROVIDER_NAME: usize = 40;
const LONGEST_DISPLAY_NAME: usize = 60;

#[derive(Clone)]
pub struct OidcSettings {
    pub issuer: Option<String>,
    pub client_id: Option<String>,
    pub client_secret: SecretSource,
    pub provider: String,
    pub display_name: String,
}

impl OidcSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            issuer: reader.optional("Oidc:Issuer"),
            client_id: reader.optional("Oidc:ClientId"),
            client_secret: SecretSource::read(reader, "Oidc:ClientSecret"),
            provider: reader.value("Oidc:Provider", "oidc".to_owned()),
            display_name: reader.value("Oidc:DisplayName", "single sign-on".to_owned()),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.issuer.is_some()
    }

    pub(super) fn check(&self, settings: &Settings, problems: &mut Problems) {
        let Some(issuer) = &self.issuer else {
            problems.add_unless(
                self.client_id.is_none() && !self.client_secret.is_set(),
                "Oidc:Issuer is required when Oidc:ClientId or Oidc:ClientSecret is set.",
            );
            return;
        };
        problems.add_unless(
            is_issuer(issuer),
            "Oidc:Issuer must be an https address without credentials, query or fragment (http only on this machine).",
        );
        problems.add_unless(self.client_id.is_some(), "Oidc:ClientId is required when Oidc:Issuer is set.");
        problems.add_unless(
            !self.client_secret.is_set_twice(),
            "Set either Oidc:ClientSecret or Oidc:ClientSecretFile, not both.",
        );
        problems.add_unless(
            is_provider_name(&self.provider),
            "Oidc:Provider must be 1 to 40 lower case letters, digits and dashes.",
        );
        problems.add_unless(
            is_name(&self.display_name, LONGEST_DISPLAY_NAME),
            "Oidc:DisplayName must be 1 to 60 characters without control characters.",
        );
        problems.add_unless(
            settings.dashboard.public_url.is_some(),
            "Dashboard:PublicUrl is required when Oidc:Issuer is set: the service sends people back to it.",
        );
    }
}

pub fn is_provider_name(name: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    (1..=LONGEST_PROVIDER_NAME).contains(&name.len()) && name.bytes().all(is_allowed)
}

pub fn is_issuer(text: &str) -> bool {
    let is_plain = |url: &Url| {
        url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none()
    };
    web_url(text).is_some_and(|url| is_plain(&url) && (url.scheme() == "https" || is_on_this_machine(&url)))
}

fn is_on_this_machine(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(name)) => name == "localhost",
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}
