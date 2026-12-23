use super::Settings;
use super::problems::Problems;
use super::reader::SettingsReader;
use crate::domains::names::usable_host_name;

#[derive(Debug, Clone)]
pub struct MailClientSettings {
    pub host_name: Option<String>,
    pub imap_port: u16,
    pub submission_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailServers {
    pub host: String,
    pub imap_port: Option<u16>,
    pub submission_port: u16,
}

impl MailClientSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            host_name: reader.optional("MailClients:Hostname"),
            imap_port: reader.value("MailClients:ImapPort", 993),
            submission_port: reader.value("MailClients:SubmissionPort", 465),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems.add_unless(
            self.host_name.as_deref().is_none_or(|name| usable_host_name(name).is_some()),
            "MailClients:Hostname must be a fully qualified host name, such as mail.example.com.",
        );
        problems.add_unless(self.imap_port > 0, "MailClients:ImapPort must be between 1 and 65535.");
        problems.add_unless(self.submission_port > 0, "MailClients:SubmissionPort must be between 1 and 65535.");
    }
}

impl MailServers {
    pub fn of_settings(settings: &Settings) -> Option<Self> {
        let clients = &settings.mail_clients;
        Some(Self {
            host: usable_host_name(clients.host_name.as_deref().unwrap_or(&settings.host_name))?,
            imap_port: settings.imap.enabled.then_some(clients.imap_port),
            submission_port: clients.submission_port,
        })
    }
}
