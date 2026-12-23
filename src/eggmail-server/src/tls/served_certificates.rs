use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::{Duration, SystemTime};

use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::metrics::{Description, Series};
use eggmail_core::secrets::SecretProtector;
use eggmail_observability::metric_catalog::{ObservedMetric, single};
use eggmail_storage::records::StoredCertificate;
use eggmail_storage::stores::config::ConfigStore;
use eggmail_tls::Certificate;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use tokio::sync::Mutex;

use super::acme_names;
use super::material::{CertificateFiles, CertificateMaterial};
use super::self_signed;
use crate::creation_lease::find_or_create;
use crate::error::Result;

const LOG_SOURCE: &str = "tls";
const FILE_SOURCE: &str = "file";
const FILE_CERTIFICATE_NAME: &str = "override";
const CREATION_LEASE: &str = "self-signed-certificate";
const SELF_SIGNED_RENEWAL_MARGIN: Duration = Duration::from_hours(30 * 24);

const EXPIRY: Description = Description {
    name: "mta.tls.certificate.expiry",
    unit: "s",
    help: "Seconds until a served TLS certificate expires",
    labels: &["name", "source"],
};
const COUNT: Description = Description {
    name: "mta.tls.certificates",
    unit: "{certificate}",
    help: "TLS certificates currently served",
    labels: &[],
};

#[derive(Debug, Clone)]
pub struct CertificateOptions {
    pub host_name: String,
    pub follows_host_name: bool,
    pub files: Option<CertificateFiles>,
    pub poll_interval: Duration,
}

pub struct ServedCertificate {
    pub name: String,
    pub source: String,
    pub subjects: Vec<String>,
    pub leaf: Certificate,
    key: Arc<CertifiedKey>,
}

impl ServedCertificate {
    fn new(name: String, source: String, subjects: Vec<String>, material: CertificateMaterial) -> Result<Arc<Self>> {
        let key = Arc::new(material.certified_key()?);
        Ok(Arc::new(Self { name, source, subjects, leaf: material.leaf, key }))
    }

    pub fn key(&self) -> &CertifiedKey {
        &self.key
    }

    pub fn is_self_signed(&self) -> bool {
        self.source == self_signed::SOURCE
    }

    fn covers(&self, host_name: &str) -> bool {
        self.subjects.iter().any(|subject| acme_names::matches(subject, host_name))
    }

    fn names(&self, host_name: &str) -> bool {
        self.subjects.iter().any(|subject| subject.eq_ignore_ascii_case(host_name))
    }
}

type FileStamps = Vec<Option<(u64, SystemTime)>>;

#[derive(PartialEq, Eq)]
struct LoadedState {
    version: i64,
    files: FileStamps,
}

pub struct ServedCertificates {
    config: ConfigStore,
    secrets: Arc<dyn SecretProtector>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    options: CertificateOptions,
    served: RwLock<Arc<[Arc<ServedCertificate>]>>,
    loaded: Mutex<Option<LoadedState>>,
}

impl fmt::Debug for ServedCertificates {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ServedCertificates").field("host_name", &self.options.host_name).finish_non_exhaustive()
    }
}

impl ResolvesServerCert for ServedCertificates {
    fn resolve(&self, client_hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        self.select(client_hello.server_name()).map(|certificate| Arc::clone(&certificate.key))
    }
}

impl ServedCertificates {
    pub fn new(
        config: ConfigStore,
        secrets: Arc<dyn SecretProtector>,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
        options: CertificateOptions,
    ) -> Self {
        let served = RwLock::new(Arc::default());
        Self { config, secrets, clock, log, options, served, loaded: Mutex::const_new(None) }
    }

    pub fn all(&self) -> Arc<[Arc<ServedCertificate>]> {
        Arc::clone(&self.served.read().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn is_only_self_signed(&self) -> bool {
        let served = self.all();
        !served.is_empty() && served.iter().all(|certificate| certificate.is_self_signed())
    }

    pub async fn start(&self) -> Result<()> {
        let find = async || {
            self.reload().await?;
            Ok((!self.needs_self_signed()).then_some(()))
        };
        find_or_create(&self.config, &*self.clock, CREATION_LEASE, find, async || self.replace_self_signed().await)
            .await?;
        if self.is_only_self_signed() {
            self.warn(&format!(
                "Serving a SELF-SIGNED certificate for {}: mail servers and browsers will not trust it, so STARTTLS \
                 and the dashboard work but show warnings. For a trusted certificate set EGGMAIL_HOSTNAME and \
                 EGGMAIL_ACME_EMAIL (free, automatic), or upload one in the dashboard.",
                self.options.host_name
            ));
        }

        Ok(())
    }

    fn needs_self_signed(&self) -> bool {
        let served = self.all();
        if served.iter().any(|certificate| !certificate.is_self_signed()) {
            return false;
        }

        let renew_before = self.clock.now() + SELF_SIGNED_RENEWAL_MARGIN;
        let is_wrong_host =
            self.options.follows_host_name && !served.iter().any(|one| one.covers(&self.options.host_name));
        is_wrong_host || served.iter().all(|certificate| certificate.leaf.not_after() < renew_before)
    }

    async fn replace_self_signed(&self) -> Result<()> {
        let stored = self.config.certificates().await?;
        for old in stored.into_iter().filter(|old| old.active && old.source == self_signed::SOURCE) {
            self.config.upsert_certificate(&StoredCertificate { active: false, ..old }).await?;
        }

        let created = self_signed::create(&self.options.host_name, &*self.secrets, self.clock.now())?;
        self.config.upsert_certificate(&created).await?;
        self.reload().await
    }

    pub async fn run(&self) {
        loop {
            tokio::time::sleep(self.options.poll_interval).await;
            if let Err(error) = self.reload_if_changed().await {
                let message = "certificate reload failed; keeping the certificates already loaded";
                self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn reload(&self) -> Result<()> {
        let mut loaded = self.loaded.lock().await;
        *loaded = Some(self.load(self.config.certificate_version().await?).await?);
        Ok(())
    }

    pub async fn reload_if_changed(&self) -> Result<()> {
        let mut loaded = self.loaded.lock().await;
        let version = self.config.certificate_version().await?;
        let is_current = |state: &LoadedState| state.version == version && state.files == self.file_stamps();
        if !loaded.as_ref().is_some_and(is_current) {
            *loaded = Some(self.load(version).await?);
        }

        Ok(())
    }

    async fn load(&self, version: i64) -> Result<LoadedState> {
        let state = LoadedState { version, files: self.file_stamps() };
        let previous = self.all();
        let stored = self.config.certificates().await?;
        let mut served: Vec<_> = self.of_files(&previous).into_iter().collect();
        served.extend(stored.iter().filter(|one| one.active).filter_map(|one| self.of_stored(one, &previous)));
        served.sort_by_key(|certificate| certificate.is_self_signed());
        if served.is_empty() && !previous.is_empty() {
            self.warn("reload produced no usable certificate; keeping the previous set");
        } else {
            *self.served.write().unwrap_or_else(PoisonError::into_inner) = served.into();
        }

        Ok(state)
    }

    fn of_stored(
        &self,
        stored: &StoredCertificate,
        previous: &[Arc<ServedCertificate>],
    ) -> Option<Arc<ServedCertificate>> {
        let now = self.clock.now();
        let name = &stored.name;
        let loaded = CertificateMaterial::of_stored(stored, &*self.secrets).and_then(|material| {
            ServedCertificate::new(name.clone(), stored.source.clone(), stored.subjects.clone(), material)
        });
        match loaded {
            Ok(certificate) if certificate.leaf.not_after() < now => {
                self.warn(&format!("certificate '{name}' expired {}; not serving it", certificate.leaf.not_after()));
                None
            }
            Ok(certificate) => Some(certificate),
            Err(error) => {
                let earlier = previous
                    .iter()
                    .find(|one| one.name == *name && one.source != FILE_SOURCE && one.leaf.not_after() > now);
                let outcome =
                    earlier.map_or("", |_| "; the certificate of that name loaded before stays in use");
                let message = format!("certificate '{name}' is unusable and was skipped{outcome}");
                self.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
                earlier.cloned()
            }
        }
    }

    fn of_files(&self, previous: &[Arc<ServedCertificate>]) -> Option<Arc<ServedCertificate>> {
        let loaded = CertificateMaterial::of_files(self.options.files.as_ref()?).and_then(|material| {
            let subjects = material.leaf.dns_names().to_vec();
            ServedCertificate::new(FILE_CERTIFICATE_NAME.to_owned(), FILE_SOURCE.to_owned(), subjects, material)
        });
        loaded
            .inspect_err(|error| {
                let message = "certificate override files could not be loaded; keeping the previous certificates";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(error));
            })
            .ok()
            .or_else(|| previous.iter().find(|one| one.source == FILE_SOURCE).cloned())
    }

    fn file_stamps(&self) -> FileStamps {
        let Some(CertificateFiles { certificate, key, password }) = &self.options.files else {
            return Vec::new();
        };
        let stamp_of = |path: &PathBuf| {
            let metadata = std::fs::metadata(path).ok()?;
            Some((metadata.len(), metadata.modified().ok()?))
        };
        [Some(certificate), key.as_ref(), password.as_ref()].into_iter().flatten().map(stamp_of).collect()
    }

    pub fn select(&self, server_name: Option<&str>) -> Option<Arc<ServedCertificate>> {
        let served = self.all();
        let asked = server_name.and_then(|name| {
            let exact = served.iter().find(|certificate| certificate.names(name));
            exact.or_else(|| served.iter().find(|certificate| certificate.covers(name)))
        });
        asked
            .or_else(|| served.iter().find(|certificate| certificate.covers(&self.options.host_name)))
            .or_else(|| served.first())
            .cloned()
    }

    pub fn metrics(self: &Arc<Self>) -> [ObservedMetric; 2] {
        let (expiring, counted) = (Arc::clone(self), Arc::clone(self));
        let expiry = move || {
            let now = expiring.clock.now();
            let series = |certificate: &Arc<ServedCertificate>| Series {
                label_values: vec![certificate.name.clone(), certificate.source.clone()],
                value: (certificate.leaf.not_after() - now).as_seconds_f64().into(),
            };
            expiring.all().iter().map(series).collect()
        };
        [ObservedMetric::gauge(EXPIRY, expiry), ObservedMetric::gauge(COUNT, move || single(counted.all().len()))]
    }

    fn warn(&self, message: &str) {
        self.log.write(LogLevel::Warning, LOG_SOURCE, message, None);
    }
}
