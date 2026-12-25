use std::fmt;
use std::net::IpAddr;

use eggmail_dkim::dns_record;
use eggmail_dns::names::reverse_lookup_name;
use eggmail_policy::sender_policy::DEFAULT_RETURN_PATH_LABEL;
use url::Url;

use super::mta_sts_policy::{self, MtaStsPolicy};
use super::names::{lower_case_name, usable_host_name};
use crate::settings::Settings;
use crate::settings::domains::{DmarcPolicy, without_prefix};
use crate::settings::mail_clients::MailServers;

const TTL_SECONDS: u32 = 3600;
pub(crate) const MX_PREFERENCE: u16 = 10;
const DOMAIN_PLACEHOLDER: &str = "{domain}";
const MAILTO: &str = "mailto:";
const HTTPS: &str = "https://";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RecordPurpose {
    Dkim,
    DkimSecond,
    ReturnPath,
    Spf,
    Dmarc,
    TlsRpt,
    MtaSts,
    MtaStsHost,
    InboundMx,
    ImapService,
    SubmissionService,
    OutlookSetup,
    CalendarService,
    ContactsService,
    BounceMx,
    ReverseDns,
}

impl RecordPurpose {
    pub fn api_name(self) -> &'static str {
        match self {
            Self::Dkim => "dkim",
            Self::DkimSecond => "dkim_ed25519",
            Self::ReturnPath => "return_path",
            Self::Spf => "spf",
            Self::Dmarc => "dmarc",
            Self::TlsRpt => "tls_rpt",
            Self::MtaSts => "mta_sts",
            Self::MtaStsHost => "mta_sts_host",
            Self::InboundMx => "inbound_mx",
            Self::ImapService => "imaps_srv",
            Self::SubmissionService => "submissions_srv",
            Self::OutlookSetup => "autodiscover_srv",
            Self::CalendarService => "caldavs_srv",
            Self::ContactsService => "carddavs_srv",
            Self::BounceMx => "bounce_mx",
            Self::ReverseDns => "ptr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Dkim => "DKIM",
            Self::DkimSecond => "DKIM (Ed25519)",
            Self::ReturnPath => "Return-path",
            Self::Spf => "SPF",
            Self::Dmarc => "DMARC",
            Self::TlsRpt => "TLS-RPT",
            Self::MtaSts => "MTA-STS",
            Self::MtaStsHost => "MTA-STS host",
            Self::InboundMx => "Inbound MX",
            Self::ImapService => "Mail apps (IMAP)",
            Self::SubmissionService => "Mail apps (sending)",
            Self::OutlookSetup => "Outlook setup",
            Self::CalendarService => "Calendars",
            Self::ContactsService => "Contacts",
            Self::BounceMx => "Bounce MX",
            Self::ReverseDns => "Reverse DNS",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordValue {
    Txt(String),
    Cname(String),
    Mx { preference: u16, host: String },
    Srv { port: u16, host: String },
    Ptr(String),
}

impl RecordValue {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Txt(_) => "TXT",
            Self::Cname(_) => "CNAME",
            Self::Mx { .. } => "MX",
            Self::Srv { .. } => "SRV",
            Self::Ptr(_) => "PTR",
        }
    }
}

impl fmt::Display for RecordValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Txt(text) | Self::Cname(text) | Self::Ptr(text) => f.write_str(text),
            Self::Mx { preference, host } => write!(f, "{preference} {host}"),
            Self::Srv { port, host } => write!(f, "0 1 {port} {host}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedRecord {
    pub purpose: RecordPurpose,
    pub host: String,
    pub value: RecordValue,
    pub ttl: u32,
    pub is_required: bool,
    pub note: String,
}

impl ExpectedRecord {
    fn required(purpose: RecordPurpose, host: String, value: RecordValue, note: impl Into<String>) -> Self {
        Self { purpose, host, value, ttl: TTL_SECONDS, is_required: true, note: note.into() }
    }

    fn advised(purpose: RecordPurpose, host: String, value: RecordValue, note: impl Into<String>) -> Self {
        Self { is_required: false, ..Self::required(purpose, host, value, note) }
    }

    pub fn key(&self) -> String {
        record_key(self.value.type_name(), &self.host)
    }
}

pub(crate) fn record_key(type_name: &str, host: &str) -> String {
    format!("{type_name}|{}", host.to_lowercase())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedDkimKey {
    pub selector: String,
    pub public_key_base64: String,
    pub companion_key_base64: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordOptions {
    pub bounce_domain: Option<String>,
    pub return_path_label: String,
    pub spf_include: Option<String>,
    pub server: Option<String>,
    pub sending_address: Option<IpAddr>,
    pub dmarc_policy: DmarcPolicy,
    pub dmarc_report_address: Option<String>,
    pub tls_report_address: Option<String>,
    pub served_policy: Option<MtaStsPolicy>,
    pub mail_servers: Option<MailServers>,
    pub web_service: Option<WebService>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebService {
    pub host: String,
    pub port: u16,
}

impl WebService {
    pub fn of_origin(origin: &str) -> Option<Self> {
        let url = Url::parse(origin).ok().filter(|url| url.scheme() == "https")?;
        Some(Self { host: usable_host_name(url.host_str()?)?, port: url.port_or_known_default()? })
    }
}

impl Default for RecordOptions {
    fn default() -> Self {
        Self {
            bounce_domain: None,
            return_path_label: DEFAULT_RETURN_PATH_LABEL.to_owned(),
            spf_include: None,
            server: None,
            sending_address: None,
            dmarc_policy: DmarcPolicy::None,
            dmarc_report_address: None,
            tls_report_address: None,
            served_policy: None,
            mail_servers: None,
            web_service: None,
        }
    }
}

impl RecordOptions {
    pub fn of_settings(settings: &Settings) -> Self {
        let server = usable_host_name(&settings.host_name);
        Self {
            bounce_domain: settings.delivery.bounce_domain.as_deref().map(lower_case_name),
            spf_include: settings.api.spf_include.as_deref().map(lower_case_name),
            sending_address: settings.delivery.public_sending_address.map(|address| address.to_canonical()),
            dmarc_policy: settings.domains.dmarc_policy,
            dmarc_report_address: settings.domains.dmarc_report_address.clone(),
            tls_report_address: settings.domains.tls_report_address.clone(),
            served_policy: MtaStsPolicy::of_settings(&settings.domains, server.as_deref()),
            mail_servers: MailServers::of_settings(settings),
            web_service: settings.dashboard.public_origin().and_then(|origin| WebService::of_origin(&origin)),
            server,
            ..Self::default()
        }
    }

    pub fn return_path_host(&self, domain: &str) -> Option<String> {
        self.bounce_domain.as_ref().map(|_| format!("{}.{}", self.return_path_label, lower_case_name(domain)))
    }

    pub fn plan(&self, domain: &str, keys: &[PublishedDkimKey], receives_mail: bool) -> Vec<ExpectedRecord> {
        let domain = &lower_case_name(domain);
        let mut records: Vec<_> = keys.iter().map(|key| dkim_record(domain, key)).collect();
        records.extend(keys.iter().filter_map(|key| companion_record(domain, key)));
        records.extend(self.return_path_record(domain));
        records.extend(self.spf_record(domain));
        records.push(self.dmarc_record(domain));
        if let (Some(policy), Some(server)) = (&self.served_policy, &self.server) {
            records.extend(self.policy_records(domain, policy, server));
        }

        if let Some(server) = &self.server {
            records.extend(receives_mail.then(|| inbound_mx_record(domain, server)));
            let mail_servers = self.mail_servers.iter().filter(|_| receives_mail);
            records.extend(mail_servers.flat_map(|servers| service_records(domain, servers)));
            let has_mail_apps = self.mail_servers.as_ref().is_some_and(|servers| servers.imap_port.is_some());
            let web = self.web_service.iter().filter(|_| receives_mail && has_mail_apps);
            records.extend(web.flat_map(|web| web_service_records(domain, web)));
            records.extend(self.bounce_domain.as_ref().map(|bounces| bounce_mx_record(bounces, server)));
            records.push(self.reverse_dns_record(server));
        }

        records
    }

    pub fn spf_value(&self) -> Option<String> {
        let include = self.spf_include.as_ref().map(|include| format!("include:{include}"));
        let sender = match (self.sending_address, &self.server) {
            (Some(IpAddr::V4(address)), _) => Some(format!("ip4:{address}")),
            (Some(IpAddr::V6(address)), _) => Some(format!("ip6:{address}")),
            (None, Some(server)) if include.is_none() => Some(format!("a:{server}")),
            (None, _) => None,
        };
        let mechanisms: Vec<_> = include.into_iter().chain(sender).collect();
        (!mechanisms.is_empty()).then(|| format!("v=spf1 {} ~all", mechanisms.join(" ")))
    }

    pub fn dmarc_value(&self, domain: &str) -> String {
        let address = report_address(self.dmarc_report_address.as_deref(), "dmarc@{domain}", domain);
        let mailbox = without_prefix(&address, MAILTO).unwrap_or(&address);
        format!("v=DMARC1; p={}; rua={MAILTO}{mailbox}", self.dmarc_policy.name())
    }

    pub fn tls_report_value(&self, domain: &str) -> String {
        let address = report_address(self.tls_report_address.as_deref(), "tls-rpt@{domain}", domain);
        let is_url = [HTTPS, MAILTO].iter().any(|scheme| without_prefix(&address, scheme).is_some());
        format!("v=TLSRPTv1; rua={}{address}", if is_url { "" } else { MAILTO })
    }

    fn return_path_record(&self, domain: &str) -> Option<ExpectedRecord> {
        let value = RecordValue::Cname(self.bounce_domain.clone()?);
        let note = "Makes bounce messages for this domain reach EggMail.";
        Some(ExpectedRecord::required(RecordPurpose::ReturnPath, self.return_path_host(domain)?, value, note))
    }

    fn spf_record(&self, domain: &str) -> Option<ExpectedRecord> {
        let note = "Authorizes this server to send for the domain. Keep a single SPF record per domain: merge this \
                    into an existing one.";
        let value = RecordValue::Txt(self.spf_value()?);
        Some(ExpectedRecord::advised(RecordPurpose::Spf, domain.to_owned(), value, note))
    }

    fn dmarc_record(&self, domain: &str) -> ExpectedRecord {
        let note = "Tells receivers what to do with mail that fails authentication and where to send reports. The \
                    default only monitors (p=none).";
        let value = RecordValue::Txt(self.dmarc_value(domain));
        ExpectedRecord::advised(RecordPurpose::Dmarc, format!("_dmarc.{domain}"), value, note)
    }

    fn policy_records(&self, domain: &str, policy: &MtaStsPolicy, server: &str) -> [ExpectedRecord; 3] {
        [
            ExpectedRecord::advised(
                RecordPurpose::TlsRpt,
                format!("_smtp._tls.{domain}"),
                RecordValue::Txt(self.tls_report_value(domain)),
                "Asks receivers to send daily TLS reports (RFC 8460) to the address in rua. Publish it only if this \
                 server receives the domain's mail.",
            ),
            ExpectedRecord::advised(
                RecordPurpose::MtaSts,
                format!("_mta-sts.{domain}"),
                RecordValue::Txt(format!("v=STSv1; id={}", policy.id())),
                format!(
                    "Announces the MTA-STS policy that EggMail serves at {}. The id changes when the policy changes. \
                     Publish it only if this server receives the domain's mail.",
                    mta_sts_policy::url_of(domain)
                ),
            ),
            ExpectedRecord::advised(
                RecordPurpose::MtaStsHost,
                mta_sts_policy::host_of(domain),
                RecordValue::Cname(server.to_owned()),
                format!(
                    "Must lead to this server ({server}) so it can serve the policy over HTTPS; its certificate has to \
                     cover mta-sts.{domain}."
                ),
            ),
        ]
    }

    fn reverse_dns_record(&self, server: &str) -> ExpectedRecord {
        let host = self.sending_address.map_or_else(|| server.to_owned(), reverse_lookup_name);
        ExpectedRecord::advised(
            RecordPurpose::ReverseDns,
            host,
            RecordValue::Ptr(server.to_owned()),
            "Advice: the reverse DNS of the sending IP should be this server's host name. It is set at whoever owns \
             the IP address (your hosting provider), not in your zone.",
        )
    }
}

fn dkim_record(domain: &str, key: &PublishedDkimKey) -> ExpectedRecord {
    ExpectedRecord::required(
        RecordPurpose::Dkim,
        dns_record::name(domain, &key.selector),
        RecordValue::Txt(dns_record::value(&key.public_key_base64)),
        "Lets receivers verify that mail from this domain is signed by EggMail.",
    )
}

fn companion_record(domain: &str, key: &PublishedDkimKey) -> Option<ExpectedRecord> {
    let public_key = key.companion_key_base64.as_deref()?;
    Some(ExpectedRecord::advised(
        RecordPurpose::DkimSecond,
        dns_record::name(domain, &dns_record::companion_selector(&key.selector)),
        RecordValue::Txt(dns_record::companion_value(public_key)),
        "A second, shorter kind of signature (Ed25519) for receivers that prefer it. Mail is signed with it too as \
         soon as this record is found.",
    ))
}

fn inbound_mx_record(domain: &str, server: &str) -> ExpectedRecord {
    ExpectedRecord::advised(
        RecordPurpose::InboundMx,
        domain.to_owned(),
        RecordValue::Mx { preference: MX_PREFERENCE, host: server.to_owned() },
        format!(
            "Makes senders deliver mail for {domain} to this server. Replace the domain's existing MX records (or keep \
             this one at the lowest preference number to make it the first choice); {server} needs an A or AAAA \
             record, and port 25 must be reachable from the Internet. With MTA-STS the mx: line of the policy has to \
             name {server} too."
        ),
    )
}

fn service_records(domain: &str, servers: &MailServers) -> Vec<ExpectedRecord> {
    let record = |purpose, service: &str, port| {
        ExpectedRecord::advised(
            purpose,
            format!("{service}._tcp.{domain}"),
            RecordValue::Srv { port, host: servers.host.clone() },
            "Lets mail apps find this server when somebody adds an address of the domain. Publish it only if the \
             domain's mailboxes are on this server.",
        )
    };
    let imap = servers.imap_port.map(|port| record(RecordPurpose::ImapService, "_imaps", port));
    let submission = record(RecordPurpose::SubmissionService, "_submissions", servers.submission_port);
    imap.into_iter().chain([submission]).collect()
}

fn web_service_records(domain: &str, web: &WebService) -> [ExpectedRecord; 3] {
    let record = |purpose, service: &str, note: &'static str| {
        ExpectedRecord::advised(
            purpose,
            format!("{service}._tcp.{domain}"),
            RecordValue::Srv { port: web.port, host: web.host.clone() },
            note,
        )
    };
    [
        record(RecordPurpose::OutlookSetup, "_autodiscover", "Lets Outlook set up an address of the domain by itself."),
        record(RecordPurpose::CalendarService, "_caldavs", "Lets calendar apps find the calendars of the domain."),
        record(RecordPurpose::ContactsService, "_carddavs", "Lets phones find the address books of the domain."),
    ]
}

fn bounce_mx_record(bounce_domain: &str, server: &str) -> ExpectedRecord {
    ExpectedRecord::advised(
        RecordPurpose::BounceMx,
        bounce_domain.to_owned(),
        RecordValue::Mx { preference: MX_PREFERENCE, host: server.to_owned() },
        "Published once by the operator for all domains: delivers bounces for the bounce domain to this server (port \
         25 reaches the bounce listener).",
    )
}

fn report_address(configured: Option<&str>, default: &str, domain: &str) -> String {
    configured.map_or(default, str::trim).replace(DOMAIN_PLACEHOLDER, domain)
}
