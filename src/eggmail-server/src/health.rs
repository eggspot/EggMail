use std::sync::Arc;
use std::time::Duration;

use eggmail_core::BoxFuture;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_observability::health::{HealthCheck, HealthChecks, HealthReport, HealthWarning};
use eggmail_storage::Storage;
use eggmail_storage::records::{AcmeRenewal, StoredCertificate};
use eggmail_storage::stores::config::ConfigStore;
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::Mutex;

use crate::settings::tls::AcmeSettings;
use crate::tls::acme::failure_category;
use crate::tls::acme::renewal::{FAILED, SOURCE as ACME_SOURCE, retried_names};
use crate::tls::self_signed::SOURCE as SELF_SIGNED_SOURCE;

const REPORT_LIFETIME: Duration = Duration::from_secs(5);
const EXPIRY_WARNING: Duration = Duration::from_hours(14 * 24);
const FAILED_CHECK_SUFFIX: &str = "_check_failed";
const LOG_SOURCE: &str = "health";

type CheckResult = Result<HealthReport, Box<dyn std::error::Error + Send + Sync>>;

pub struct StorageCheck(pub Arc<Storage>);

pub struct CertificateCheck {
    pub config: ConfigStore,
    pub clock: Arc<dyn Clock>,
    pub acme: AcmeSettings,
}

pub struct HealthMonitor {
    checks: HealthChecks,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    latest: Mutex<Option<(Duration, Arc<HealthReport>)>>,
}

impl HealthMonitor {
    pub fn new(checks: Vec<Arc<dyn HealthCheck>>, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self { checks: HealthChecks::new(checks), clock, log, latest: Mutex::default() }
    }

    pub async fn report(&self) -> Arc<HealthReport> {
        let mut latest = self.latest.lock().await;
        if let Some((read_at, report)) = &*latest
            && self.clock.elapsed_since(*read_at) < REPORT_LIFETIME
        {
            return Arc::clone(report);
        }

        let mut report = self.checks.run().await;
        for warning in report.warnings.iter_mut().filter(|warning| warning.code.ends_with(FAILED_CHECK_SUFFIX)) {
            let message = format!("{}: {}", warning.code, warning.message);
            self.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
            warning.message = "A health check failed; see the server log.".to_owned();
        }

        let report = Arc::new(report);
        *latest = Some((self.clock.monotonic(), Arc::clone(&report)));
        report
    }
}

impl HealthCheck for StorageCheck {
    fn name(&self) -> &str {
        "storage"
    }

    fn check(&self) -> BoxFuture<'_, CheckResult> {
        Box::pin(async {
            let health = self.0.maintenance.health().await?;
            let warnings = health.warnings.iter().map(|code| warning(code, message_of(code)));
            Ok(HealthReport { is_ready: health.is_ready, warnings: warnings.collect(), details: health.details })
        })
    }
}

impl HealthCheck for CertificateCheck {
    fn name(&self) -> &str {
        "certificates"
    }

    fn check(&self) -> BoxFuture<'_, CheckResult> {
        Box::pin(async {
            let mut active = self.config.certificates().await?;
            active.retain(|certificate| certificate.active);
            let mut report = HealthReport::ready();
            report.warnings.extend(certificate_warnings(&active, self.clock.now()));
            if self.acme.enabled {
                let renewals = self.config.acme_renewals().await?;
                report.warnings.extend(acme_warning(&self.acme, &active, renewals, self.clock.now()));
            }

            Ok(report)
        })
    }
}

fn certificate_warnings(active: &[StoredCertificate], now: OffsetDateTime) -> Vec<HealthWarning> {
    let mut codes = Vec::new();
    if !active.is_empty() && are_self_signed(active) {
        codes.push("self_signed_certificate");
    }

    let first_expiry = active.iter().filter(|one| !is_self_signed(one)).map(|one| one.not_after).min();
    if let Some(expires_at) = first_expiry {
        if expires_at <= now {
            codes.push("certificate_expired");
        } else if expires_at <= now + EXPIRY_WARNING {
            codes.push("certificate_expiring");
        }
    }

    codes.into_iter().map(|code| warning(code, message_of(code))).collect()
}

fn acme_warning(
    settings: &AcmeSettings,
    active: &[StoredCertificate],
    renewals: Vec<AcmeRenewal>,
    now: OffsetDateTime,
) -> Option<HealthWarning> {
    let retried = retried_names(settings, active);
    let is_failing = |renewal: &AcmeRenewal| renewal.status == FAILED && retried.contains(&renewal.certificate_name);
    let mut failing: Vec<_> = renewals.into_iter().filter(is_failing).collect();
    failing.sort_by_key(|renewal| {
        (renewal.certificate_name != settings.certificate_name, renewal.certificate_name.clone())
    });
    if let Some(first) = failing.first() {
        return Some(warning("acme_failing", failure_message(first, failing.len() - 1, active, now)));
    }

    let is_configured = |certificate: &StoredCertificate| {
        certificate.source == ACME_SOURCE && certificate.name == settings.certificate_name && certificate.not_after > now
    };
    if settings.domains.is_empty() || active.iter().any(is_configured) {
        return None;
    }

    let meanwhile = if are_self_signed(active) {
        "Until it is issued the server uses a self-signed certificate; this takes a few minutes after the first start."
    } else {
        "Until it is issued the server keeps using the certificate it has."
    };
    let names = settings.domains.join(", ");
    let message =
        format!("The certificate for {names} is being requested from the certificate authority. {meanwhile}");
    Some(warning("acme_pending", message))
}

fn failure_message(
    renewal: &AcmeRenewal,
    more: usize,
    active: &[StoredCertificate],
    now: OffsetDateTime,
) -> String {
    let is_previous =
        |one: &&StoredCertificate| one.source == ACME_SOURCE && one.name == renewal.certificate_name;
    let previous_expiry = active.iter().filter(is_previous).map(|one| one.not_after).max();
    let serving = match previous_expiry {
        Some(expired_at) if expired_at <= now => format!("The previous certificate expired on {}.", day_of(expired_at)),
        Some(expires_at) => format!("The previous certificate stays in use until {}.", day_of(expires_at)),
        None if are_self_signed(active) => {
            "Until one is issued the server uses a self-signed certificate.".to_owned()
        }
        None => "The server keeps using the certificate it has.".to_owned(),
    };
    let next = renewal.next_attempt_at.map_or(String::new(), |at| format!(" Next attempt: {} UTC.", minute_of(at)));
    let more = match more {
        0 => String::new(),
        1 => " (1 more certificate failing.)".to_owned(),
        more => format!(" ({more} more certificates failing.)"),
    };
    let times = if renewal.failures == 1 { "time" } else { "times" };
    format!(
        "Getting a certificate from the certificate authority failed {} {times} in a row: {}.{next} {serving}{more} \
         Details: server log and the ACME renewals in the admin certificates page.",
        renewal.failures,
        failure_category::describe(renewal.last_error.as_deref())
    )
}

fn is_self_signed(certificate: &StoredCertificate) -> bool {
    certificate.source == SELF_SIGNED_SOURCE
}

fn are_self_signed(certificates: &[StoredCertificate]) -> bool {
    certificates.iter().all(is_self_signed)
}

fn day_of(at: OffsetDateTime) -> String {
    at.format(format_description!("[year]-[month]-[day]")).expect("a date has a plain form")
}

fn minute_of(at: OffsetDateTime) -> String {
    at.format(format_description!("[year]-[month]-[day] [hour]:[minute]")).expect("a time has a plain form")
}

fn warning(code: &str, message: String) -> HealthWarning {
    HealthWarning { code: code.to_owned(), message }
}

fn message_of(code: &str) -> String {
    match code {
        "sqlite_sync_off" => {
            "SQLite runs with synchronous=OFF: a process kill is safe, but an operating system crash or power loss can \
             corrupt the database and lose queued mail that was already acknowledged. Set Sqlite:SyncMode to Normal \
             or Full, or use PostgreSQL, if you need power-loss safety."
        }
        "queue_persistence_memory" => {
            "Queued mail is held in memory only and is lost when the server restarts (Sqlite:QueuePersistence=Memory)."
        }
        "self_signed_certificate" => {
            "The server is using a SELF-SIGNED certificate: mail servers and browsers will not trust it. Set \
             EGGMAIL_HOSTNAME and EGGMAIL_ACME_EMAIL for a free trusted certificate (ACME), or upload one under \
             Certificates."
        }
        "certificate_expiring" => "A TLS certificate expires within 14 days.",
        "certificate_expired" => "A TLS certificate has expired.",
        _ => return format!("Warning: {code}"),
    }
    .to_owned()
}
