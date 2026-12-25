use std::time::Duration;

use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::records::{Domain, Lease, Tenant};

use super::names;
use super::registration::{DomainRegistrar, RegisteredDomain};
use super::zone_file;
use crate::domains::dkim_keys::plan_records;
use crate::error::{Result, ServerError};

pub const LEASE_NAME: &str = "domains-bootstrap";
pub const DEFAULT_TENANT_NAME: &str = "Default";
pub const DEFAULT_TENANT_SLUG: &str = "default";
const LEASE: Duration = Duration::from_mins(2);
const LOG_SOURCE: &str = "domains";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedDomain {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegistrationReport {
    pub registered: Vec<String>,
    pub already_registered: Vec<String>,
    pub skipped: Vec<SkippedDomain>,
    pub is_left_to_another_replica: bool,
}

enum Outcome {
    Registered(Box<RegisteredDomain>),
    AlreadyRegistered,
    Skipped { level: LogLevel, reason: String, explanation: String },
}

pub async fn register_listed_domains(
    listed: &[String],
    max_domains_per_tenant: usize,
    registrar: &DomainRegistrar,
    log: &dyn MtaLog,
) -> Result<RegistrationReport> {
    let mut names: Vec<String> = Vec::new();
    for listed in listed {
        let name = names::normalize(listed).unwrap_or_else(|| listed.trim().to_owned());
        if !names.contains(&name) {
            names.push(name);
        }
    }

    if names.is_empty() {
        return Ok(RegistrationReport::default());
    }

    let owner = format!("{LEASE_NAME}-{}", ids::compact(ids::new_id()));
    let config = &registrar.config;
    let Some(lease) = config.acquire_lease(LEASE_NAME, &owner, LEASE, registrar.clock.now()).await? else {
        let message = format!(
            "Domains:Bootstrap was not applied by this replica: another replica holds the lease '{LEASE_NAME}' (it is \
             applying it, or died while doing so and the lease runs out within 2 minutes; then restart this replica or \
             add the domains in the dashboard)."
        );
        log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        return Ok(RegistrationReport { is_left_to_another_replica: true, ..RegistrationReport::default() });
    };
    let work = ListedRegistration { registrar, max_domains_per_tenant, log, lease };
    let report = work.register(names).await;
    config.release_lease(LEASE_NAME, &owner).await?;
    Ok(report)
}

struct ListedRegistration<'r> {
    registrar: &'r DomainRegistrar,
    max_domains_per_tenant: usize,
    log: &'r dyn MtaLog,
    lease: Lease,
}

impl ListedRegistration<'_> {
    async fn register(&self, names: Vec<String>) -> RegistrationReport {
        let mut report = RegistrationReport::default();
        let tenant = match self.ensure_tenant().await {
            Ok(tenant) => tenant,
            Err(error) => {
                let reason = format!("no tenant to register the domains for: {error}");
                self.write(LogLevel::Error, &format!("Domains:Bootstrap could not start: {reason}"));
                report.skipped.extend(names.into_iter().map(|name| SkippedDomain { name, reason: reason.clone() }));
                return report;
            }
        };
        let mut remaining = names.into_iter();
        while let Some(name) = remaining.next() {
            if !self.keeps_lease().await {
                self.write(
                    LogLevel::Warning,
                    "Domains:Bootstrap lost its lease while registering domains; the rest is left to the replica that \
                     holds it now.",
                );
                let lost = |name| SkippedDomain { name, reason: "lease lost".to_owned() };
                report.skipped.extend(std::iter::once(name).chain(remaining).map(lost));
                break;
            }

            match self.register_one(&tenant, &name).await {
                Outcome::Registered(created) => {
                    self.describe(&tenant, &created);
                    report.registered.push(name);
                }
                Outcome::AlreadyRegistered => report.already_registered.push(name),
                Outcome::Skipped { level, reason, explanation } => {
                    self.write(level, &format!("Domains:Bootstrap: {explanation}"));
                    report.skipped.push(SkippedDomain { name, reason });
                }
            }
        }

        report
    }

    async fn register_one(&self, tenant: &Tenant, name: &str) -> Outcome {
        let skipped = |level, reason: &str, explanation: String| Outcome::Skipped {
            level,
            reason: reason.to_owned(),
            explanation,
        };
        if names::normalize(name).is_none() {
            let explanation = format!("entry '{name}' is not a valid domain name; skipped.");
            return skipped(LogLevel::Error, "not a valid domain name", explanation);
        }

        match self.try_to_register(tenant, name).await {
            Ok(outcome) => outcome,
            Err(error) if error.is_conflict() => skipped(
                LogLevel::Warning,
                "registered meanwhile",
                format!("{name} was registered by someone else while it was being added; left as it is."),
            ),
            Err(error) => skipped(LogLevel::Error, &error.to_string(), format!("registering {name} failed: {error}")),
        }
    }

    async fn try_to_register(&self, tenant: &Tenant, name: &str) -> Result<Outcome> {
        let config = &self.registrar.config;
        match config.find_domain(name).await? {
            Some(Domain { tenant_id, .. }) if tenant_id == tenant.id => return Ok(Outcome::AlreadyRegistered),
            Some(_) => {
                return Ok(Outcome::Skipped {
                    level: LogLevel::Warning,
                    reason: "registered by another tenant".to_owned(),
                    explanation: format!("{name} is already registered by another tenant; left alone."),
                });
            }
            None => {}
        }

        let limit = self.max_domains_per_tenant;
        if config.domains(Some(tenant.id)).await?.len() >= limit {
            return Ok(Outcome::Skipped {
                level: LogLevel::Warning,
                reason: "tenant domain limit reached".to_owned(),
                explanation: format!(
                    "{name} skipped, the tenant already has {limit} domains (Api:MaxDomainsPerTenant)."
                ),
            });
        }

        Ok(Outcome::Registered(Box::new(self.registrar.register(tenant.id, name).await?)))
    }

    fn describe(&self, tenant: &Tenant, created: &RegisteredDomain) {
        let RegisteredDomain { domain, key } = created;
        self.write(LogLevel::Information, &format!("Registered {} for tenant '{}'.", domain.name, tenant.name));
        let options = &self.registrar.options;
        let records = plan_records(domain, std::slice::from_ref(key), domain.created_at, options, None, false);
        for line in zone_file::report(&domain.name, &records).lines().filter(|line| !line.is_empty()) {
            self.write(LogLevel::Information, line);
        }
    }

    async fn keeps_lease(&self) -> bool {
        let Self { registrar, lease, .. } = self;
        registrar.config.renew_lease(lease, LEASE, registrar.clock.now()).await.unwrap_or(false)
    }

    async fn ensure_tenant(&self) -> Result<Tenant> {
        if let Some(tenant) = self.oldest_enabled_tenant().await? {
            return Ok(tenant);
        }

        let now = self.registrar.clock.now();
        let tenant = Tenant {
            id: ids::new_id_at(now),
            name: DEFAULT_TENANT_NAME.to_owned(),
            slug: DEFAULT_TENANT_SLUG.to_owned(),
            enabled: true,
            created_at: now,
            store_attachments: false,
            external_id: None,
            quota_bytes: None,
            policy_json: None,
            sending_address_id: None,
        };
        match self.registrar.config.upsert_tenant(&tenant).await {
            Ok(()) => {
                self.write(
                    LogLevel::Information,
                    &format!(
                        "Created the tenant '{DEFAULT_TENANT_NAME}' for the domains of Domains:Bootstrap (there was no \
                         enabled tenant yet)."
                    ),
                );
                Ok(tenant)
            }
            Err(error) if error.is_conflict() => self.oldest_enabled_tenant().await?.ok_or_else(|| {
                ServerError::new(format!(
                    "every tenant is suspended and the tenant name or slug '{DEFAULT_TENANT_NAME}' is taken; activate \
                     a tenant in the dashboard or add the domains there."
                ))
            }),
            Err(error) => Err(error.into()),
        }
    }

    async fn oldest_enabled_tenant(&self) -> Result<Option<Tenant>> {
        let tenants = self.registrar.config.tenants().await?;
        Ok(tenants.into_iter().filter(|tenant| tenant.enabled).min_by_key(|tenant| (tenant.created_at, tenant.id)))
    }

    fn write(&self, level: LogLevel, message: &str) {
        self.log.write(level, LOG_SOURCE, message, None);
    }
}
