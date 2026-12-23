use std::net::IpAddr;
use std::path::PathBuf;
use std::time::Duration;

use eggmail_http_client::Url;

use super::Settings;
use super::layers::HOST_NAME_KEY;
use super::problems::Problems;
use super::reader::SettingsReader;
use super::smtp::EVERY_ADDRESS;
use super::values::named_values;
use crate::tls::acme_names;

pub const LETS_ENCRYPT_URL: &str = "https://acme-v02.api.letsencrypt.org/directory";
pub const LETS_ENCRYPT_STAGING_URL: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";
pub const ZERO_SSL_URL: &str = "https://acme.zerossl.com/v2/DV90";

#[derive(Debug, Clone)]
pub struct TlsSettings {
    pub certificate_path: Option<PathBuf>,
    pub key_path: Option<PathBuf>,
    pub pfx_password_file: Option<PathBuf>,
    pub poll_interval: Duration,
    pub reports_enabled: bool,
    pub report_contact: Option<String>,
}

impl TlsSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            certificate_path: reader.optional("Tls:CertificatePath"),
            key_path: reader.optional("Tls:KeyPath"),
            pfx_password_file: reader.optional("Tls:PfxPasswordFile"),
            poll_interval: reader.value("Tls:PollInterval", Duration::from_secs(30)),
            reports_enabled: reader.value("Tls:ReportingEnabled", true),
            report_contact: reader.optional("Tls:ReportContact"),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        let has_certificate = self.certificate_path.is_some();
        problems.add_unless(
            self.key_path.is_none() || has_certificate,
            "Tls:KeyPath is set without Tls:CertificatePath.",
        );
        problems.add_unless(
            self.pfx_password_file.is_none() || has_certificate,
            "Tls:PfxPasswordFile is set without Tls:CertificatePath.",
        );
        problems.add_unless(!self.poll_interval.is_zero(), "Tls:PollInterval must be positive.");
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AcmeChallenge {
    #[default]
    Auto,
    Http01,
    Dns01,
}

named_values!(AcmeChallenge { "Auto" => Self::Auto, "Http01" => Self::Http01, "Dns01" => Self::Dns01 });

#[derive(Clone)]
pub struct AcmeSettings {
    pub enabled: bool,
    pub directory_url: String,
    pub directory: Option<String>,
    pub email: Option<String>,
    pub domains: Vec<String>,
    pub certificate_name: String,
    pub challenge: AcmeChallenge,
    pub http_port: u16,
    pub http_address: IpAddr,
    pub external_account_id: Option<String>,
    pub external_account_key: Option<String>,
    pub external_account_key_file: Option<PathBuf>,
    pub dns_provider: String,
    pub cloudflare_token: Option<String>,
    pub cloudflare_token_file: Option<PathBuf>,
    pub propagation_delay: Duration,
    pub renew_at_remaining_share: f64,
    pub check_interval: Duration,
    pub uses_renewal_info: bool,
}

pub fn known_directory(name: &str) -> Option<String> {
    let compact: String = name.trim().to_ascii_lowercase().chars().filter(|c| !matches!(c, '-' | '_')).collect();
    match compact.as_str() {
        "letsencrypt" | "letsencryptproduction" | "le" => Some(LETS_ENCRYPT_URL.to_owned()),
        "letsencryptstaging" | "lestaging" | "staging" => Some(LETS_ENCRYPT_STAGING_URL.to_owned()),
        "zerossl" => Some(ZERO_SSL_URL.to_owned()),
        _ => web_url(name).map(|_| name.trim().to_owned()),
    }
}

pub(super) fn web_url(text: &str) -> Option<Url> {
    Url::parse(text.trim()).ok().filter(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
}

impl AcmeSettings {
    pub(super) fn read(reader: &SettingsReader<'_>, host_name: &str) -> Self {
        let enabled = reader.value("Acme:Enabled", false);
        let domains: Vec<String> = reader.values("Acme:Domains");
        let for_this_server = || if enabled { vec![host_name.to_owned()] } else { Vec::new() };
        Self {
            enabled,
            directory_url: reader.value("Acme:DirectoryUrl", LETS_ENCRYPT_URL.to_owned()),
            directory: reader.optional("Acme:Directory"),
            email: reader.optional("Acme:Email"),
            domains: if domains.is_empty() { for_this_server() } else { domains },
            certificate_name: reader.value("Acme:CertificateName", "default".to_owned()),
            challenge: reader.value("Acme:Challenge", AcmeChallenge::Auto),
            http_port: reader.value("Acme:Http01ListenPort", 80),
            http_address: reader.value("Acme:Http01BindAddress", EVERY_ADDRESS),
            external_account_id: reader.optional("Acme:EabKeyId"),
            external_account_key: reader.optional("Acme:EabHmacKey"),
            external_account_key_file: reader.optional("Acme:EabHmacKeyFile"),
            dns_provider: reader.value("Acme:DnsProvider", "Cloudflare".to_owned()),
            cloudflare_token: reader.optional("Acme:CloudflareApiToken"),
            cloudflare_token_file: reader.optional("Acme:CloudflareApiTokenFile"),
            propagation_delay: reader.value("Acme:PropagationDelay", Duration::from_secs(30)),
            renew_at_remaining_share: reader.value("Acme:RenewAtRemainingFraction", 1.0 / 3.0),
            check_interval: reader.value("Acme:CheckInterval", Duration::from_hours(1)),
            uses_renewal_info: reader.value("Acme:UseRenewalInfo", true),
        }
    }

    pub fn authority_url(&self) -> Option<String> {
        match &self.directory {
            Some(directory) => known_directory(directory),
            None => web_url(&self.directory_url).map(|_| self.directory_url.trim().to_owned()),
        }
    }

    pub fn has_dns_credentials(&self) -> bool {
        self.cloudflare_token.is_some() || self.cloudflare_token_file.is_some()
    }

    pub fn uses_dns(&self) -> bool {
        match self.challenge {
            AcmeChallenge::Dns01 => true,
            AcmeChallenge::Http01 => false,
            AcmeChallenge::Auto => self.has_dns_credentials(),
        }
    }

    pub fn uses_http(&self) -> bool {
        !self.uses_dns()
    }

    pub(super) fn check(&self, settings: &Settings, problems: &mut Problems) {
        if !self.enabled {
            return;
        }

        self.check_authority(problems);
        problems.add_unless(
            self.dns_provider.trim().eq_ignore_ascii_case("Cloudflare"),
            format!("Acme:DnsProvider '{}' is not supported (only Cloudflare).", self.dns_provider),
        );
        problems.add_unless(
            self.challenge != AcmeChallenge::Dns01 || self.has_dns_credentials(),
            "Acme:CloudflareApiToken or Acme:CloudflareApiTokenFile is required when Acme:Challenge is Dns01.",
        );
        problems.add_unless(
            self.renew_at_remaining_share > 0.0 && self.renew_at_remaining_share < 1.0,
            "Acme:RenewAtRemainingFraction must be between 0 and 1 (exclusive).",
        );
        problems.add_unless(!self.check_interval.is_zero(), "Acme:CheckInterval must be positive.");
        let has_external_key = self.external_account_key.is_some() || self.external_account_key_file.is_some();
        problems.add_unless(
            self.external_account_id.is_some() == has_external_key,
            "Acme:EabKeyId and Acme:EabHmacKey (or Acme:EabHmacKeyFile) must be set together (external account \
             binding).",
        );
        self.check_names(settings, problems);
        if self.uses_http() {
            self.check_listener(settings, problems);
        }
    }

    fn check_authority(&self, problems: &mut Problems) {
        let Some(url) = self.authority_url().and_then(|url| web_url(&url)) else {
            problems.add(match &self.directory {
                None => "Acme:DirectoryUrl must be an absolute http(s) URL.".to_owned(),
                Some(_) => "Acme:Directory must be LetsEncrypt, LetsEncryptStaging, ZeroSsl or the absolute http(s) \
                            URL of an ACME directory."
                    .to_owned(),
            });
            return;
        };
        let is_plain =
            url.username().is_empty() && url.password().is_none() && url.query().is_none() && url.fragment().is_none();
        problems.add_unless(
            is_plain,
            "Acme:Directory / Acme:DirectoryUrl must not contain credentials (user:password@), a query string or a \
             fragment.",
        );
    }

    fn check_names(&self, settings: &Settings, problems: &mut Problems) {
        for name in &self.domains {
            let Err(problem) = acme_names::normalize(name) else {
                continue;
            };
            let is_host_name = self.domains.len() == 1 && name.eq_ignore_ascii_case(&settings.host_name);
            problems.add(if is_host_name {
                format!(
                    "Acme is enabled without Acme:Domains, so the certificate is for the {HOST_NAME_KEY}, and '{name}' \
                     is not a public host name: set Hostname to the name of this server, for example mail.example.com."
                )
            } else {
                format!("Acme:Domains: {problem}")
            });
        }

        let has_wildcard = self.domains.iter().any(|name| acme_names::is_wildcard(name.trim()));
        problems.add_unless(
            !has_wildcard || self.uses_dns(),
            "Acme:Domains has a wildcard name, which only DNS-01 can prove: set Acme:CloudflareApiToken (or \
             Acme:CloudflareApiTokenFile) and, if Acme:Challenge is Http01, set it to Auto or Dns01.",
        );
    }

    fn check_listener(&self, settings: &Settings, problems: &mut Problems) {
        let port = self.http_port;
        problems.add_unless(port != 0, "Acme:Http01ListenPort must be between 1 and 65535.");
        problems.add_unless(
            !settings.dashboard.uses_port(port),
            format!(
                "Acme:Http01ListenPort {port} is the port of the dashboard (Dashboard:HttpPort / Dashboard:HttpsPort); \
                 the challenge listener needs a port of its own (it answers nothing but \
                 /.well-known/acme-challenge/)."
            ),
        );
        problems.add_unless(
            settings.smtp.enabled_listeners().all(|(_, listener)| listener.port != port),
            format!("Acme:Http01ListenPort {port} is also the port of an SMTP listener."),
        );
        problems.add_unless(
            !settings.imap.enabled || settings.imap.port != port,
            format!("Acme:Http01ListenPort {port} is also the port of Imap:Port."),
        );
    }
}
