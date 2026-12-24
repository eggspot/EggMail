use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::clock::Clock;
use eggmail_core::jitter::Jitter;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_core::{hex, ids};
use eggmail_storage::records::{AcmeAccount, AcmeRenewal, Lease, StoredCertificate};
use eggmail_storage::stores::config::ConfigStore;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::LOG_SOURCE;
use super::authority::{AuthorityAccount, CertificateAuthority, CertificateOrder, ExternalAccount, IssuedCertificate};
use super::cloudflare::CloudflareRecords;
use super::error::{AcmeError, AcmeErrorKind};
use super::http_challenges::HttpChallenges;
use super::proof::ProofOfControl;
use super::renewal_advice::{RenewalAdvice, RenewalRules};
use crate::error::{Result, ServerError};
use crate::settings::tls::{AcmeChallenge, AcmeSettings};
use crate::tls::acme_names;

pub const SOURCE: &str = "acme";
pub const ORDERING: &str = "ordering";
pub const ISSUED: &str = "issued";
pub const FAILED: &str = "failed";

const LEASE_DURATION: Duration = Duration::from_mins(20);
const LISTENER_START_WAIT: Duration = Duration::from_secs(30);
const LISTENER_RETRY: Duration = Duration::from_mins(5);
const SHORTEST_CHECK_DELAY: Duration = Duration::from_secs(30);
const FIRST_BACKOFF: Duration = Duration::from_mins(10);
const LONGEST_BACKOFF: Duration = Duration::from_hours(6);
const LONGEST_ASKED_WAIT: Duration = Duration::from_hours(24);
const MAX_DOUBLINGS: u32 = 10;
const NAME_SET_DIGEST_BYTES: usize = 4;

pub struct CertificateRenewalParts {
    pub config: ConfigStore,
    pub secrets: Arc<dyn SecretProtector>,
    pub authority: CertificateAuthority,
    pub dns: Option<CloudflareRecords>,
    pub http: Option<Arc<HttpChallenges>>,
    pub settings: AcmeSettings,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub jitter: Jitter,
}

pub struct CertificateRenewal {
    parts: CertificateRenewalParts,
    owner: String,
}

impl CertificateRenewal {
    pub fn new(parts: CertificateRenewalParts) -> Self {
        Self { parts, owner: format!("acme-{}", ids::compact(ids::new_id())) }
    }

    pub async fn run(&self) {
        loop {
            if let Err(error) = self.check_once().await {
                self.parts.log.write(LogLevel::Error, LOG_SOURCE, "renewal check failed", Some(&error));
            }

            tokio::time::sleep(self.next_check_delay().await).await;
        }
    }

    pub async fn next_check_delay(&self) -> Duration {
        let longest = self.parts.settings.check_interval;
        match self.earliest_retry().await {
            Ok(None) => longest,
            Ok(Some(retry_at)) => {
                let wait = Duration::try_from(retry_at - self.parts.clock.now()).unwrap_or_default();
                wait.max(SHORTEST_CHECK_DELAY).min(longest)
            }
            Err(error) => {
                let message = "could not read the renewal state to plan the next check";
                self.parts.log.write(LogLevel::Debug, LOG_SOURCE, message, Some(&error));
                longest
            }
        }
    }

    async fn earliest_retry(&self) -> Result<Option<OffsetDateTime>> {
        let retried = retried_names(&self.parts.settings, &self.parts.config.certificates().await?);
        let renewals = self.parts.config.acme_renewals().await?;
        let failed = renewals.into_iter().filter(|one| one.status == FAILED && retried.contains(&one.certificate_name));
        Ok(failed.filter_map(|renewal| renewal.next_attempt_at).min())
    }

    pub async fn check_once(&self) -> Result<bool> {
        let settings = &self.parts.settings;
        if !settings.enabled {
            return Ok(false);
        }

        let mut has_issued = false;
        if !settings.domains.is_empty() {
            let names = acme_names::normalize_all(&settings.domains).map_err(ServerError::new)?;
            has_issued |= self.renew(&settings.certificate_name, &names, false).await?;
        }

        let certificates = self.parts.config.certificates().await?;
        let others = certificates.into_iter().filter(|one| is_renewable(one) && one.name != settings.certificate_name);
        for certificate in others {
            has_issued |= self.renew(&certificate.name, &certificate.subjects, false).await?;
        }

        Ok(has_issued)
    }

    pub async fn request(&self, names: &[String]) -> Result<bool> {
        if !self.parts.settings.enabled {
            return Err(ServerError::new("ACME is not enabled on this server (Acme:Enabled)."));
        }

        let wanted = sorted(acme_names::normalize_all(names).map_err(ServerError::new)?);
        let configured = sorted(acme_names::normalize_all(&self.parts.settings.domains).map_err(ServerError::new)?);
        let name =
            if wanted == configured { self.parts.settings.certificate_name.clone() } else { name_of_set(&wanted) };
        self.renew(&name, &wanted, true).await
    }

    async fn renew(&self, name: &str, names: &[String], is_requested: bool) -> Result<bool> {
        let CertificateRenewalParts { config, log, clock, .. } = &self.parts;
        let now = clock.now();
        let current = self.certificate_of(name).await?;
        if !is_requested {
            let renewal = self.renewal_of(name).await?;
            if !self.is_due(name, current.as_ref(), names, renewal.as_ref(), now).await || is_waiting(&renewal, now) {
                return Ok(false);
            }
        }

        let lease_name = format!("acme-renew:{name}");
        let Some(lease) = config.acquire_lease(&lease_name, &self.owner, LEASE_DURATION, now).await? else {
            log.write(LogLevel::Debug, LOG_SOURCE, &format!("another replica is renewing '{name}'"), None);
            return Ok(false);
        };
        let renewed = self.renew_under(&lease, name, names, current.as_ref(), is_requested).await;
        config.release_lease(&lease_name, &self.owner).await?;
        renewed
    }

    async fn renew_under(
        &self,
        lease: &Lease,
        name: &str,
        names: &[String],
        current: Option<&StoredCertificate>,
        is_requested: bool,
    ) -> Result<bool> {
        let now = self.parts.clock.now();
        let renewal = self.renewal_of(name).await?;
        if !is_requested && (is_waiting(&renewal, now) || self.was_just_renewed(name, current).await?) {
            return Ok(false);
        }

        let renewal = renewal.unwrap_or_else(|| AcmeRenewal {
            certificate_name: name.to_owned(),
            status: ORDERING.to_owned(),
            last_attempt_at: None,
            next_attempt_at: None,
            failures: 0,
            last_error: None,
            challenge_state_json: None,
            advice_json: None,
        });
        let kept = match self.order(names, current, &renewal, now).await {
            Ok(issued) => self.keep(lease, name, names, current, &issued, now).await.map_err(AcmeError::from),
            Err(error) => Err(error),
        };
        match kept {
            Ok(is_kept) => Ok(is_kept),
            Err(error) => {
                self.note_failure(lease, renewal, &error, now).await?;
                Ok(false)
            }
        }
    }

    async fn order(
        &self,
        names: &[String],
        current: Option<&StoredCertificate>,
        renewal: &AcmeRenewal,
        now: OffsetDateTime,
    ) -> Result<IssuedCertificate, AcmeError> {
        let CertificateRenewalParts { config, authority, log, .. } = &self.parts;
        let (name, directory) = (&renewal.certificate_name, authority.directory_url());
        let proof = self.proof_for(names, name)?;
        if let ProofOfControl::Http { challenges, .. } = proof {
            challenges.wait_for_listener(LISTENER_START_WAIT).await?;
        }

        let message = format!("ordering certificate '{name}' for {} ({}, {directory})", names.join(", "), proof.name());
        log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        let ordering = AcmeRenewal {
            status: ORDERING.to_owned(),
            last_attempt_at: Some(now),
            next_attempt_at: None,
            challenge_state_json: None,
            ..renewal.clone()
        };
        config.upsert_acme_renewal(&ordering).await?;

        let shares_a_name = |stored: &&StoredCertificate| stored.subjects.iter().any(|subject| names.contains(subject));
        let replaced_chain = current.filter(shares_a_name).map(|stored| stored.chain_pem.as_str());
        let order = CertificateOrder { names, proof, replaced_chain };
        let known = config.acme_account(directory).await?;
        let Some(account) = self.restore(known.as_ref()).await? else {
            return authority.issue(&self.register(known.as_ref(), now).await?, &order).await;
        };
        match authority.issue(&account, &order).await {
            Err(error) if error.kind == AcmeErrorKind::AccountUnknown => {
                let message = format!(
                    "the CA does not know the stored ACME account for {directory}; registering a new one for \
                     certificate '{name}'"
                );
                log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
                authority.issue(&self.register(known.as_ref(), now).await?, &order).await
            }
            outcome => outcome,
        }
    }

    fn proof_for<'a>(&'a self, names: &[String], certificate_name: &'a str) -> Result<ProofOfControl<'a>, AcmeError> {
        let CertificateRenewalParts { settings, dns, http, .. } = &self.parts;
        let propagation_delay = settings.propagation_delay;
        match (settings.challenge, dns) {
            (AcmeChallenge::Dns01 | AcmeChallenge::Auto, Some(records)) => {
                return Ok(ProofOfControl::Dns { records, propagation_delay });
            }
            (AcmeChallenge::Dns01, None) => {
                return Err(AcmeError::new(
                    "Acme:Challenge=Dns01 needs a DNS provider: set Acme:CloudflareApiToken (or \
                     Acme:CloudflareApiTokenFile).",
                ));
            }
            (AcmeChallenge::Http01, _) | (AcmeChallenge::Auto, None) => {}
        }

        if let Some(wildcard) = names.iter().find(|name| acme_names::is_wildcard(name)) {
            return Err(AcmeError::new(format!(
                "'{wildcard}' is a wildcard name, which only DNS-01 can prove (RFC 8555 section 8.3); set \
                 Acme:CloudflareApiToken (DNS-01 with Cloudflare) or remove the wildcard."
            )));
        }

        let challenges = http.as_deref().ok_or_else(|| {
            AcmeError::new("HTTP-01 is not available on this server (the built-in challenge listener is not running).")
        })?;
        Ok(ProofOfControl::Http { challenges, certificate_name })
    }

    async fn restore(&self, stored: Option<&AcmeAccount>) -> Result<Option<AuthorityAccount>, AcmeError> {
        let Some((stored, url)) = stored.and_then(|stored| Some((stored, stored.account_url.clone()?))) else {
            return Ok(None);
        };
        let key = self.parts.secrets.unprotect(&stored.account_key_protected, SecretPurpose::AcmeAccountKey)?;
        self.parts.authority.restore(url, Zeroizing::new(key)).await.map(Some)
    }

    async fn register(
        &self,
        replaced: Option<&AcmeAccount>,
        now: OffsetDateTime,
    ) -> Result<AuthorityAccount, AcmeError> {
        let CertificateRenewalParts { config, secrets, authority, settings, .. } = &self.parts;
        let email = settings.email.as_deref();
        let account = authority.register(email, external_account(settings)?.as_ref()).await?;
        config
            .upsert_acme_account(&AcmeAccount {
                id: replaced.map_or_else(|| ids::new_id_at(now), |replaced| replaced.id),
                directory_url: authority.directory_url().to_owned(),
                email: email.unwrap_or_default().to_owned(),
                account_key_protected: secrets.protect(&account.key, SecretPurpose::AcmeAccountKey)?,
                account_url: Some(account.url.clone()),
                created_at: now,
            })
            .await?;
        Ok(account)
    }

    async fn keep(
        &self,
        lease: &Lease,
        name: &str,
        names: &[String],
        current: Option<&StoredCertificate>,
        issued: &IssuedCertificate,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let CertificateRenewalParts { config, secrets, log, .. } = &self.parts;
        if !self.still_holds(lease, name, "the CA was issuing; the certificate of this order is discarded").await? {
            return Ok(false);
        }

        config
            .upsert_certificate(&StoredCertificate {
                id: current.map_or_else(|| ids::new_id_at(now), |current| current.id),
                name: name.to_owned(),
                subjects: names.to_vec(),
                not_before: issued.leaf.not_before(),
                not_after: issued.leaf.not_after(),
                chain_pem: issued.chain_pem.clone(),
                private_key_protected: secrets.protect(&issued.key, SecretPurpose::TlsPrivateKey)?,
                source: SOURCE.to_owned(),
                thumbprint: issued.leaf.sha256(),
                active: true,
                version: 0,
                created_at: now,
            })
            .await?;
        config
            .upsert_acme_renewal(&AcmeRenewal {
                certificate_name: name.to_owned(),
                status: ISSUED.to_owned(),
                last_attempt_at: Some(now),
                next_attempt_at: None,
                failures: 0,
                last_error: None,
                challenge_state_json: None,
                advice_json: None,
            })
            .await?;
        let message = format!("certificate '{name}' issued, valid until {}", issued.leaf.not_after());
        log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        Ok(true)
    }

    async fn note_failure(
        &self,
        lease: &Lease,
        renewal: AcmeRenewal,
        error: &AcmeError,
        now: OffsetDateTime,
    ) -> Result<()> {
        let name = renewal.certificate_name.clone();
        if !self.still_holds(lease, &name, &format!("this order failed ({error}); nothing is recorded")).await? {
            return Ok(());
        }

        let failures = renewal.failures + 1;
        let retry_at = now + wait_after(failures, error);
        let failed = AcmeRenewal {
            status: FAILED.to_owned(),
            last_attempt_at: Some(now),
            next_attempt_at: Some(retry_at),
            failures,
            last_error: Some(error.message.clone()),
            challenge_state_json: None,
            ..renewal
        };
        self.parts.config.upsert_acme_renewal(&failed).await?;
        let outcome = if error.kind == AcmeErrorKind::ListenerUnavailable { "not started" } else { "failed" };
        let message =
            format!("certificate order for '{name}' {outcome} (attempt {failures}); next try {retry_at}: {error}");
        self.parts.log.write(LogLevel::Error, LOG_SOURCE, &message, None);
        Ok(())
    }

    async fn still_holds(&self, lease: &Lease, name: &str, meanwhile: &str) -> Result<bool> {
        let is_held = self.parts.config.renew_lease(lease, LEASE_DURATION, self.parts.clock.now()).await?;
        if !is_held {
            let message = format!("the renewal lease of '{name}' was taken over by another replica while {meanwhile}");
            self.parts.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        }

        Ok(is_held)
    }

    async fn is_due(
        &self,
        name: &str,
        current: Option<&StoredCertificate>,
        names: &[String],
        renewal: Option<&AcmeRenewal>,
        now: OffsetDateTime,
    ) -> bool {
        let settings = &self.parts.settings;
        let Some(current) = current.filter(|current| sorted(current.subjects.clone()) == sorted(names.to_vec())) else {
            return true;
        };
        let advice =
            if settings.uses_renewal_info { Some(self.advice_for(name, current, renewal, now).await) } else { None };
        let rules = RenewalRules {
            renew_at_remaining_share: settings.renew_at_remaining_share,
            check_interval: settings.check_interval,
        };
        let window = advice.and_then(|advice| advice.window);
        rules.is_due(window.as_ref(), current.not_before, current.not_after, now)
    }

    async fn advice_for(
        &self,
        name: &str,
        current: &StoredCertificate,
        renewal: Option<&AcmeRenewal>,
        now: OffsetDateTime,
    ) -> RenewalAdvice {
        let stored = renewal.and_then(|renewal| renewal.advice_json.as_deref());
        let known = RenewalAdvice::parse(stored, &current.thumbprint);
        if let Some(known) = known.as_ref().filter(|known| !known.is_outdated(now)) {
            return known.clone();
        }

        let advice = self.ask_for_advice(current, known.as_ref(), now).await;
        let saved = match serde_json::to_string(&advice) {
            Ok(json) => self.parts.config.set_acme_advice(name, Some(&json)).await.map_err(ServerError::from),
            Err(error) => Err(ServerError::new(error.to_string())),
        };
        if let Err(error) = saved {
            let message = format!(
                "the renewal advice for certificate '{name}' could not be saved ({error}); using it for this check only"
            );
            self.parts.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        }

        advice
    }

    async fn ask_for_advice(
        &self,
        current: &StoredCertificate,
        previous: Option<&RenewalAdvice>,
        now: OffsetDateTime,
    ) -> RenewalAdvice {
        let CertificateRenewalParts { authority, log, jitter, .. } = &self.parts;
        let (name, thumbprint) = (&current.name, &current.thumbprint);
        match authority.renewal_suggestion(&current.chain_pem).await {
            Ok(None) => {
                let message =
                    format!("the CA offers no renewal information; certificate '{name}' renews by its lifetime");
                log.write(LogLevel::Debug, LOG_SOURCE, &message, None);
                RenewalAdvice::without_renewal_info(thumbprint, now)
            }
            Ok(Some(suggestion)) => {
                let advice = RenewalAdvice::of_suggestion(thumbprint, &suggestion, previous, now, jitter);
                let planned_before = previous.and_then(|previous| previous.window).map(|window| window.renew_at);
                if let Some(window) = advice.window.filter(|window| Some(window.renew_at) != planned_before) {
                    let link = advice.explanation_url.as_ref().map(|url| format!(" ({url})")).unwrap_or_default();
                    let message = format!(
                        "the CA suggests renewing certificate '{name}' between {} and {}; planned for {}{link}",
                        window.start, window.end, window.renew_at
                    );
                    log.write(LogLevel::Information, LOG_SOURCE, &message, None);
                }

                advice
            }
            Err(error) => {
                let advice = RenewalAdvice::after_failure(thumbprint, previous, now, &error);
                let fallback = if advice.window.is_some() { "earlier window" } else { "lifetime rule" };
                let message = format!(
                    "renewal information for certificate '{name}' is unavailable ({error}); using the {fallback}, \
                     asking again at {}",
                    advice.next_check_at
                );
                log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
                advice
            }
        }
    }

    async fn certificate_of(&self, name: &str) -> Result<Option<StoredCertificate>> {
        let stored = self.parts.config.certificates().await?.into_iter();
        Ok(stored.filter(|one| is_renewable(one) && one.name == name).max_by_key(|one| one.not_after))
    }

    async fn was_just_renewed(&self, name: &str, known: Option<&StoredCertificate>) -> Result<bool> {
        let stored = self.certificate_of(name).await?;
        Ok(stored.is_some_and(|stored| known.is_none_or(|known| known.thumbprint != stored.thumbprint)))
    }

    async fn renewal_of(&self, name: &str) -> Result<Option<AcmeRenewal>> {
        let renewals = self.parts.config.acme_renewals().await?;
        Ok(renewals.into_iter().find(|renewal| renewal.certificate_name == name))
    }
}

pub fn retried_names(settings: &AcmeSettings, certificates: &[StoredCertificate]) -> HashSet<String> {
    let configured = (!settings.domains.is_empty()).then(|| settings.certificate_name.clone());
    let renewed = certificates.iter().filter(|certificate| is_renewable(certificate));
    renewed.map(|certificate| certificate.name.clone()).chain(configured).collect()
}

fn external_account(settings: &AcmeSettings) -> Result<Option<ExternalAccount>, AcmeError> {
    let Some(key_id) = settings.external_account_id.clone() else {
        return Ok(None);
    };
    let key = match (&settings.external_account_key, &settings.external_account_key_file) {
        (Some(key), _) => key.clone(),
        (None, Some(file)) => std::fs::read_to_string(file).map_err(|error| {
            AcmeError::new(format!("Acme:EabHmacKeyFile '{}' cannot be read: {error}", file.display()))
        })?,
        (None, None) => return Ok(None),
    };
    Ok(Some(ExternalAccount { key_id, key: Zeroizing::new(key) }))
}

fn is_renewable(certificate: &StoredCertificate) -> bool {
    certificate.active && certificate.source == SOURCE
}

fn is_waiting(renewal: &Option<AcmeRenewal>, now: OffsetDateTime) -> bool {
    renewal.as_ref().and_then(|renewal| renewal.next_attempt_at).is_some_and(|next| next > now)
}

fn wait_after(failures: i64, error: &AcmeError) -> Duration {
    if error.kind == AcmeErrorKind::ListenerUnavailable {
        return LISTENER_RETRY;
    }

    let doublings = u32::try_from(failures.saturating_sub(1)).unwrap_or(MAX_DOUBLINGS).min(MAX_DOUBLINGS);
    let backoff = (FIRST_BACKOFF * (1 << doublings)).min(LONGEST_BACKOFF);
    backoff.max(error.retry_after.unwrap_or_default().min(LONGEST_ASKED_WAIT))
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names
}

fn name_of_set(names: &[String]) -> String {
    match names {
        [name] => format!("{SOURCE}:{name}"),
        _ => {
            let set = digest(&SHA256, names.join("\n").as_bytes());
            let first = names.first().map_or("", String::as_str);
            format!("{SOURCE}:{first}+{}", hex::encode(&set.as_ref()[..NAME_SET_DIGEST_BYTES]))
        }
    }
}
