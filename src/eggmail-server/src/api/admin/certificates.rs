use std::sync::Arc;

use axum::Router;
use axum::routing::get;
use eggmail_core::email_address::is_valid_host_name;
use eggmail_core::secrets::SecretPurpose;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{AcmeRenewal, StoredCertificate};
use eggmail_tls::Certificate;
use serde::{Deserialize, Serialize};
use time::Duration;

use crate::api::answers::{self, Answer, optional_time};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::json::Base64Bytes;
use crate::api::text::is_blank;
use crate::api::{Api, BASE_PATH};
use crate::domains::names::is_address;
use crate::error::ServerError;
use crate::tls::certificate_orders::OrderStart;
use crate::tls::material::{CertificateMaterial, certificates_in};
use crate::tls::self_signed;

const MAX_CERTIFICATE_BYTES: usize = 256 * 1024;
const MAX_KEY_BYTES: usize = 64 * 1024;
const MAX_ORDERED_NAMES: usize = 10;
const CLOCK_DIFFERENCE: Duration = Duration::DAY;
const UPLOAD: &str = "upload";
const CERTIFICATE_PEM: &str = "certificatePem";
const KEY_PEM: &str = "privateKeyPem";
const PFX: &str = "pfxBase64";
const UNUSABLE_KEY: &str = "The private key is not valid, is encrypted, or does not belong to the first certificate.";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UploadRequest {
    certificate_pem: Option<String>,
    private_key_pem: Option<String>,
    pfx_base64: Option<Base64Bytes>,
    pfx_password: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OrderRequest {
    domains: Option<Vec<String>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CertificateAnswer {
    id: String,
    name: String,
    subject: String,
    issuer: String,
    san: Vec<String>,
    not_before: String,
    not_after: String,
    source: &'static str,
    active: bool,
    thumbprint: String,
}

#[derive(Serialize)]
struct OrderAnswer {
    status: &'static str,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RenewalAnswer {
    certificate_name: String,
    status: String,
    last_attempt_at: Option<String>,
    next_attempt_at: Option<String>,
    failures: i64,
    last_error: Option<String>,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/certificates", get(list).post(upload))
        .route("/certificates/acme", get(list_renewals).post(order))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let certificates = call.api.storage.config.certificates().await?;
    answers::ok(&certificates.into_iter().map(CertificateAnswer::of).collect::<Vec<_>>())
}

async fn upload(call: Call) -> Answer {
    call.admin().await?;
    let request = call.read::<UploadRequest>().await?;
    let reading = tokio::task::spawn_blocking(move || request.material()).await;
    let stopped = |error| ApiError::failed(ServerError::new("reading a certificate stopped").caused_by(error));
    let material = reading.map_err(stopped)??;
    let now = call.api.clock.now();
    let leaf = &material.leaf;
    if leaf.not_after() <= now {
        return Err(ApiError::invalid(CERTIFICATE_PEM, "The certificate has expired."));
    }

    if leaf.not_before() > now + CLOCK_DIFFERENCE {
        return Err(ApiError::invalid(CERTIFICATE_PEM, "The certificate is not valid yet."));
    }

    if leaf.dns_names().is_empty() {
        return Err(ApiError::invalid(CERTIFICATE_PEM, "The certificate names no host."));
    }

    let config = &call.api.storage.config;
    let thumbprint = leaf.sha256();
    let certificate = StoredCertificate {
        id: ids::new_id_at(now),
        name: format!("{UPLOAD}:{thumbprint}"),
        subjects: leaf.dns_names().to_vec(),
        not_before: leaf.not_before(),
        not_after: leaf.not_after(),
        chain_pem: material.chain_pem(),
        private_key_protected: call.api.secrets.protect(material.key.secret_der(), SecretPurpose::TlsPrivateKey)?,
        source: UPLOAD.to_owned(),
        thumbprint,
        active: true,
        version: 0,
        created_at: now,
    };
    let stored = config.certificates().await?;
    if stored.iter().any(|existing| existing.name == certificate.name) {
        return Err(ApiError::conflict("This certificate was uploaded before."));
    }

    config.upsert_certificate(&certificate).await?;
    let placeholders = stored.into_iter().filter(|other| other.active && other.source == self_signed::SOURCE);
    for placeholder in placeholders {
        config.upsert_certificate(&StoredCertificate { active: false, ..placeholder }).await?;
    }

    let location = format!("{BASE_PATH}/admin/certificates/{}", ids::compact(certificate.id));
    answers::created(&location, &CertificateAnswer::of(certificate))
}

async fn order(call: Call) -> Answer {
    call.admin().await?;
    let request = call.read::<OrderRequest>().await?;
    let mut names = Vec::new();
    for name in request.domains.unwrap_or_default() {
        let name = name.trim().to_lowercase();
        if !names.contains(&name) {
            names.push(name);
        }
    }

    let mut errors = FieldErrors::default();
    if names.is_empty() || names.len() > MAX_ORDERED_NAMES {
        errors.add("domains", format!("Give 1 to {MAX_ORDERED_NAMES} domain names."));
    } else {
        for name in names.iter().filter(|name| !can_be_certified(name)) {
            errors.add("domains", format!("\"{name}\" is not a valid host name."));
        }
    }

    errors.check()?;
    let message = format!(
        "Certificate requested for {} (HTTP-01 or DNS-01, as configured). The result is recorded under GET \
         {BASE_PATH}/admin/certificates/acme.",
        names.join(", ")
    );
    match call.api.certificate_orders.start(names) {
        OrderStart::Started => answers::accepted(&OrderAnswer { status: "pending", message }),
        OrderStart::AlreadyRunning => Err(ApiError::conflict("A certificate order is already running.")),
        OrderStart::NotConfigured => Err(ApiError::not_ready(
            "ACME is not configured on this server (Acme:Enabled, a DNS provider and an email address).",
        )),
    }
}

async fn list_renewals(call: Call) -> Answer {
    call.admin().await?;
    let renewals = call.api.storage.config.acme_renewals().await?;
    let to_answer = |renewal: AcmeRenewal| RenewalAnswer {
        certificate_name: renewal.certificate_name,
        status: renewal.status,
        last_attempt_at: optional_time(renewal.last_attempt_at),
        next_attempt_at: optional_time(renewal.next_attempt_at),
        failures: renewal.failures,
        last_error: renewal.last_error,
    };
    answers::ok(&renewals.into_iter().map(to_answer).collect::<Vec<_>>())
}

pub(crate) fn source_name(stored: &str) -> &'static str {
    match stored {
        self_signed::SOURCE => "self_signed",
        UPLOAD => UPLOAD,
        _ => "acme",
    }
}

pub(crate) fn subject_of(certificate: &StoredCertificate) -> String {
    leaf_of(certificate).map_or_else(|| certificate.name.clone(), |leaf| leaf.subject())
}

fn leaf_of(certificate: &StoredCertificate) -> Option<Certificate> {
    Certificate::parse(certificates_in(&certificate.chain_pem).ok()?.first()?)
}

fn can_be_certified(name: &str) -> bool {
    let host = name.strip_prefix("*.").unwrap_or(name);
    is_valid_host_name(host) && host.contains('.') && !host.contains('_') && !is_address(host)
}

impl UploadRequest {
    fn material(&self) -> Result<CertificateMaterial, ApiError> {
        let archive = self.pfx_base64.as_ref().map(|archive| &archive.0).filter(|archive| !archive.is_empty());
        let chain = self.certificate_pem.as_deref().filter(|chain| !is_blank(Some(chain)));
        let is_too_large = chain.is_some_and(|chain| chain.len() > MAX_CERTIFICATE_BYTES)
            || archive.is_some_and(|archive| archive.len() > MAX_CERTIFICATE_BYTES)
            || self.private_key_pem.as_ref().is_some_and(|key| key.len() > MAX_KEY_BYTES);
        if is_too_large {
            return Err(ApiError::too_large("The certificate material is too large."));
        }

        match (chain, archive) {
            (Some(chain), None) => self.of_pem(chain),
            (None, Some(archive)) => {
                let password = self.pfx_password.as_deref().unwrap_or_default();
                let material = CertificateMaterial::of_archive(archive, password);
                let material = material.map_err(|error| ApiError::invalid(PFX, error.to_string()))?;
                material.certified_key().map_err(|error| ApiError::invalid(PFX, error.to_string()))?;
                Ok(material)
            }
            _ => {
                let problem = "Give either a PEM certificate with its private key, or a PFX file.";
                Err(ApiError::invalid(CERTIFICATE_PEM, problem))
            }
        }
    }

    fn of_pem(&self, chain: &str) -> Result<CertificateMaterial, ApiError> {
        let key = self.private_key_pem.as_deref().filter(|key| !is_blank(Some(key)));
        let key = key.ok_or_else(|| ApiError::invalid(KEY_PEM, "A PEM private key is required."))?;
        let unreadable = |_| ApiError::invalid(CERTIFICATE_PEM, "The text is not a PEM certificate chain.");
        let certificates = certificates_in(chain).map_err(unreadable)?;
        let leaf = certificates.first();
        let leaf = leaf.ok_or_else(|| ApiError::invalid(CERTIFICATE_PEM, "No PEM certificate found."))?;
        if Certificate::parse(leaf).is_none() {
            return Err(ApiError::invalid(CERTIFICATE_PEM, "The first certificate is not readable."));
        }

        let unusable = |_| ApiError::invalid(KEY_PEM, UNUSABLE_KEY);
        let material = CertificateMaterial::of_pem(chain, key).map_err(unusable)?;
        material.certified_key().map_err(unusable)?;
        Ok(material)
    }
}

impl CertificateAnswer {
    fn of(certificate: StoredCertificate) -> Self {
        let leaf = leaf_of(&certificate);
        Self {
            id: ids::compact(certificate.id),
            subject: leaf.as_ref().map_or_else(|| certificate.name.clone(), Certificate::subject),
            issuer: leaf.as_ref().map(Certificate::issuer).unwrap_or_default(),
            name: certificate.name,
            san: certificate.subjects,
            not_before: timestamps::iso_milliseconds(certificate.not_before),
            not_after: timestamps::iso_milliseconds(certificate.not_after),
            source: source_name(&certificate.source),
            active: certificate.active,
            thumbprint: certificate.thumbprint,
        }
    }
}
