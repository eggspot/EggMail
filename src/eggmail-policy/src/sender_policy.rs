use eggmail_core::EmailAddress;
use eggmail_storage::records::{Domain, DomainStatus, Tenant};
use uuid::Uuid;

use crate::invalid_option::InvalidOption;

pub const DEFAULT_RETURN_PATH_LABEL: &str = "bounce";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SenderPolicyOptions {
    pub max_recipients_per_message: usize,
    pub allows_subdomains: bool,
    pub requires_owned_envelope_domain: bool,
    pub allows_null_envelope_sender: bool,
}

impl Default for SenderPolicyOptions {
    fn default() -> Self {
        Self {
            max_recipients_per_message: 100,
            allows_subdomains: true,
            requires_owned_envelope_domain: true,
            allows_null_envelope_sender: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderRejection {
    pub code: &'static str,
    pub smtp_code: u16,
    pub enhanced_code: &'static str,
    pub message: String,
}

impl SenderRejection {
    fn permanent(code: &'static str, message: impl Into<String>) -> Self {
        Self { code, smtp_code: 550, enhanced_code: "5.7.1", message: message.into() }
    }

    pub fn is_temporary(&self) -> bool {
        self.smtp_code / 100 == 4
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ApprovedSender<'a> {
    pub domain: &'a Domain,
    pub is_failing_verification: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReturnPath {
    pub host: String,
    pub is_dedicated: bool,
}

impl ReturnPath {
    pub fn select(sending_domain: Option<&Domain>, shared_bounce_domain: &str) -> Self {
        let dedicated = sending_domain
            .filter(|domain| domain.return_path_verified)
            .and_then(|domain| domain.return_path_host.as_deref())
            .map(normalized)
            .filter(|host| !host.is_empty());
        match dedicated {
            Some(host) => Self { host, is_dedicated: true },
            None => Self { host: normalized(shared_bounce_domain), is_dedicated: false },
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SenderPolicy {
    options: SenderPolicyOptions,
}

impl SenderPolicy {
    pub fn new(options: SenderPolicyOptions) -> Result<Self, InvalidOption> {
        InvalidOption::unless(options.max_recipients_per_message >= 1, "a message needs room for one recipient")?;
        Ok(Self { options })
    }

    pub fn approve<'a>(
        &self,
        tenant: &Tenant,
        envelope_from: &EmailAddress,
        header_from_domain: Option<&str>,
        domains: &'a [Domain],
    ) -> Result<ApprovedSender<'a>, SenderRejection> {
        if !tenant.enabled {
            return Err(SenderRejection::permanent(
                "tenant_disabled",
                "This account is disabled and cannot send mail.",
            ));
        }

        let header_domain = header_from_domain.filter(|domain| !domain.trim().is_empty()).map(normalized);
        if envelope_from.is_null() && !self.options.allows_null_envelope_sender {
            return Err(SenderRejection::permanent(
                "null_sender_not_allowed",
                "A sender address is required: the null reverse-path is not accepted for submissions.",
            ));
        }

        let by_header = header_domain
            .as_deref()
            .map(|domain| self.approve_domain(tenant.id, domain, domains, "From header domain"))
            .transpose()?;
        let must_own_envelope = self.options.requires_owned_envelope_domain || by_header.is_none();
        let by_envelope = (!envelope_from.is_null() && must_own_envelope)
            .then(|| self.approve_domain(tenant.id, envelope_from.domain(), domains, "envelope sender domain"))
            .transpose()?;
        let Some(domain) = by_header.or(by_envelope) else {
            return Err(SenderRejection::permanent("sender_required", "No sender domain could be determined."));
        };

        let is_failing_verification =
            [by_header, by_envelope].iter().flatten().any(|domain| domain.status == DomainStatus::TemporaryFailure);
        Ok(ApprovedSender { domain, is_failing_verification })
    }

    pub fn check_recipient_count(&self, recipients: usize) -> Result<(), SenderRejection> {
        let max = self.options.max_recipients_per_message;
        if recipients <= max {
            return Ok(());
        }

        Err(SenderRejection {
            code: "too_many_recipients",
            smtp_code: 452,
            enhanced_code: "4.5.3",
            message: format!("Too many recipients: at most {max} per message."),
        })
    }

    fn approve_domain<'a>(
        &self,
        tenant_id: Uuid,
        name: &str,
        domains: &'a [Domain],
        role: &str,
    ) -> Result<&'a Domain, SenderRejection> {
        let Some(domain) = self.closest_domain(tenant_id, name, domains) else {
            let message = format!(
                "The {role} '{name}' is not registered to this account. \
                 Add and verify the domain in the dashboard before sending from it."
            );
            return Err(SenderRejection::permanent("sender_domain_not_registered", message));
        };

        let registered = &domain.name;
        match domain.status {
            DomainStatus::Pending | DomainStatus::Verifying => {
                let message = format!(
                    "The domain '{registered}' is not verified yet. \
                     Publish its DNS records and wait for verification to complete."
                );
                Err(SenderRejection::permanent("sender_domain_not_verified", message))
            }
            DomainStatus::Failed => {
                let message = format!(
                    "Verification of the domain '{registered}' failed and sending is blocked. \
                     Repair its DNS records and verify again."
                );
                Err(SenderRejection::permanent("sender_domain_verification_failed", message))
            }
            DomainStatus::Verified | DomainStatus::TemporaryFailure if domain.sending_paused => {
                let message = format!("Sending is paused for the domain '{registered}'.");
                Err(SenderRejection::permanent("sending_paused", message))
            }
            DomainStatus::Verified | DomainStatus::TemporaryFailure => Ok(domain),
        }
    }

    fn closest_domain<'a>(&self, tenant_id: Uuid, name: &str, domains: &'a [Domain]) -> Option<&'a Domain> {
        domains
            .iter()
            .filter(|domain| domain.tenant_id == tenant_id && self.covers(&domain.name, name))
            .max_by_key(|domain| domain.name.len())
    }

    fn covers(&self, registered: &str, name: &str) -> bool {
        if registered.eq_ignore_ascii_case(name) {
            return true;
        }

        let Some(start) = name.len().checked_sub(registered.len()).filter(|start| *start > 0) else {
            return false;
        };
        let (name, registered) = (name.as_bytes(), registered.as_bytes());
        self.options.allows_subdomains && name[start - 1] == b'.' && name[start..].eq_ignore_ascii_case(registered)
    }
}

fn normalized(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}
