use std::net::IpAddr;
use std::path::PathBuf;

use super::reader::SettingsReader;
use super::smtp::EVERY_ADDRESS;

#[derive(Debug, Clone)]
pub struct DashboardSettings {
    pub http_port: u16,
    pub https_port: u16,
    pub bind_address: IpAddr,
    pub https_enabled: bool,
}

impl DashboardSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            http_port: reader.value("Dashboard:HttpPort", 8080),
            https_port: reader.value("Dashboard:HttpsPort", 8443),
            bind_address: reader.value("Dashboard:BindAddress", EVERY_ADDRESS),
            https_enabled: reader.value("Dashboard:HttpsEnabled", true),
        }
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
