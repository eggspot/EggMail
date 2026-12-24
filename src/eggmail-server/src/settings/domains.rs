use std::time::Duration;

use super::problems::Problems;
use super::reader::SettingsReader;
use super::values::named_values;
use crate::domains::names;

const LONGEST_POLICY_AGE: Duration = Duration::from_secs(31_557_600);
const MAX_REPORT_ADDRESS_LENGTH: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DmarcPolicy {
    #[default]
    None,
    Quarantine,
    Reject,
}

named_values!(DmarcPolicy {
    "none" => Self::None,
    "quarantine" => Self::Quarantine,
    "reject" => Self::Reject,
});

impl DmarcPolicy {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Quarantine => "quarantine",
            Self::Reject => "reject",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ServedMtaStsMode {
    #[default]
    Off,
    None,
    Testing,
    Enforce,
}

named_values!(ServedMtaStsMode {
    "Off" => Self::Off,
    "None" => Self::None,
    "Testing" => Self::Testing,
    "Enforce" => Self::Enforce,
});

#[derive(Debug, Clone)]
pub struct DomainsSettings {
    pub registered_at_start: Vec<String>,
    pub dmarc_policy: DmarcPolicy,
    pub dmarc_report_address: Option<String>,
    pub tls_report_address: Option<String>,
    pub mta_sts_mode: ServedMtaStsMode,
    pub mta_sts_max_age: Duration,
    pub mta_sts_mx: Vec<String>,
}

impl DomainsSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            registered_at_start: reader.values("Domains:Bootstrap"),
            dmarc_policy: reader.value("Domains:DmarcPolicy", DmarcPolicy::None),
            dmarc_report_address: reader.optional("Domains:DmarcReportAddress"),
            tls_report_address: reader.optional("Domains:TlsReportAddress"),
            mta_sts_mode: reader.value("Domains:MtaStsMode", ServedMtaStsMode::Off),
            mta_sts_max_age: reader.value("Domains:MtaStsMaxAge", Duration::from_hours(7 * 24)),
            mta_sts_mx: reader.values("Domains:MtaStsMx"),
        }
    }

    pub(super) fn check(&self, host_name: &str, problems: &mut Problems) {
        for name in &self.registered_at_start {
            problems.add_unless(
                names::normalize(name).is_some(),
                format!("Domains:Bootstrap entry '{name}' is not a valid domain name (such as mail.example.com)."),
            );
        }

        problems.add_unless(
            (Duration::from_mins(1)..=LONGEST_POLICY_AGE).contains(&self.mta_sts_max_age),
            "Domains:MtaStsMaxAge must be between 1 minute and 31557600 seconds (RFC 8461).",
        );
        for mx in &self.mta_sts_mx {
            problems.add_unless(
                names::normalize_policy_mx(mx).is_some(),
                format!(
                    "Domains:MtaStsMx entry '{mx}' is not a fully qualified host name without a trailing dot (a single \
                     leading '*.' is allowed)."
                ),
            );
        }

        problems.add_unless(
            self.dmarc_report_address.as_deref().is_none_or(is_report_mailbox),
            "Domains:DmarcReportAddress must be one e-mail address (it is written into the rua tag of a DNS record; \
             no ';', ',' or white space). {domain} stands for the sending domain.",
        );
        problems.add_unless(
            self.tls_report_address.as_deref().is_none_or(|text| is_report_mailbox(text) || is_report_url(text)),
            "Domains:TlsReportAddress must be one e-mail address or one https:// URL (it is written into the rua tag \
             of a DNS record; no ';', ',' or white space). {domain} stands for the sending domain.",
        );
        problems.add_unless(
            self.mta_sts_mode == ServedMtaStsMode::Off || names::usable_host_name(host_name).is_some(),
            "Domains:MtaStsMode needs a fully qualified Hostname: mta-sts.<domain> has to point at it and it is the \
             default mx: line of the policy.",
        );
    }
}

fn is_report_mailbox(text: &str) -> bool {
    let text = text.trim();
    let address = without_prefix(text, "mailto:").unwrap_or(text);
    let is_mailbox = |(local, domain): (&str, &str)| !local.is_empty() && !domain.is_empty() && !domain.contains('@');
    is_safe_in_a_record(text) && address.split_once('@').is_some_and(is_mailbox)
}

fn is_report_url(text: &str) -> bool {
    let text = text.trim();
    is_safe_in_a_record(text) && without_prefix(text, "https://").is_some_and(|rest| !rest.is_empty())
}

fn is_safe_in_a_record(text: &str) -> bool {
    let is_unsafe = |c: char| c.is_whitespace() || c.is_control() || matches!(c, ';' | ',' | '"' | '\\');
    (1..=MAX_REPORT_ADDRESS_LENGTH).contains(&text.len()) && !text.contains(is_unsafe)
}

pub(crate) fn without_prefix<'t>(text: &'t str, prefix: &str) -> Option<&'t str> {
    let start = text.get(..prefix.len())?;
    start.eq_ignore_ascii_case(prefix).then(|| &text[prefix.len()..])
}
