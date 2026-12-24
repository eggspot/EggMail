use std::net::IpAddr;
use std::path::PathBuf;

use eggmail_core::IpNetwork;
use url::Position;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::smtp::EVERY_ADDRESS;
use super::tls::web_url;

#[derive(Debug, Clone)]
pub struct DashboardSettings {
    pub http_port: u16,
    pub https_port: u16,
    pub bind_address: IpAddr,
    pub https_enabled: bool,
    pub public_url: Option<String>,
    pub trusted_proxies: Vec<IpNetwork>,
}

impl DashboardSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            http_port: reader.value("Dashboard:HttpPort", 8080),
            https_port: reader.value("Dashboard:HttpsPort", 8443),
            bind_address: reader.value("Dashboard:BindAddress", EVERY_ADDRESS),
            https_enabled: reader.value("Dashboard:HttpsEnabled", true),
            public_url: reader.optional("Dashboard:PublicUrl"),
            trusted_proxies: reader.values("Dashboard:TrustedProxies"),
        }
    }

    pub fn public_origin(&self) -> Option<String> {
        let url = web_url(self.public_url.as_deref()?)?;
        let is_plain = url.username().is_empty() && url.password().is_none();
        (is_plain && &url[Position::BeforePath..] == "/").then(|| url.origin().ascii_serialization())
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems.add_unless(
            self.public_url.is_none() || self.public_origin().is_some(),
            "Dashboard:PublicUrl must be an http or https address without credentials, path, query or fragment, \
             such as https://mail.example.com.",
        );
    }

    pub fn uses_port(&self, port: u16) -> bool {
        port == self.http_port || (self.https_enabled && port == self.https_port)
    }
}

#[derive(Clone)]
pub struct FirstAdministratorSettings {
    pub user_name: String,
    pub password: Option<String>,
    pub password_file: Option<PathBuf>,
}

impl FirstAdministratorSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            user_name: reader.value("Dashboard:BootstrapAdminUser", "admin".to_owned()),
            password: reader.optional("Dashboard:BootstrapAdminPassword"),
            password_file: reader.optional("Dashboard:BootstrapAdminPasswordFile"),
        }
    }
}
