use std::sync::Arc;
use std::time::Duration;

use eggmail_core::jitter::Jitter;
use eggmail_server::settings::tls::AcmeSettings;
use eggmail_server::tls::acme::http_challenges::HttpChallenges;
use eggmail_server::tls::acme::renewal::{CertificateRenewal, CertificateRenewalParts};
use eggmail_storage::records::{AcmeRenewal, StoredCertificate};
use eggmail_testkit::PlainSecrets;

use crate::acme_rig::{AcmeRig, EMAIL, HOST, owned};
use crate::fake_cloudflare::TOKEN;
use crate::mock_authority::{problem, renewal_window};
use crate::settings_rig::valid;
use crate::stores::{TestStore, only};

pub(crate) const CERTIFICATE_NAME: &str = "default";
pub(crate) const LEASE_NAME: &str = "acme-renew:default";

pub(crate) struct RenewalRig<'a> {
    pub(crate) acme: AcmeRig,
    pub(crate) store: &'a TestStore,
}

impl<'a> RenewalRig<'a> {
    pub(crate) async fn start(store: &'a TestStore) -> Self {
        let acme = AcmeRig::sharing(Arc::clone(&store.clock), Arc::clone(&store.log)).await;
        Self { acme, store }
    }

    pub(crate) fn renewal(&self) -> CertificateRenewal {
        self.renewal_with(|_| {})
    }

    pub(crate) fn renewal_with(&self, change: impl FnOnce(&mut CertificateRenewalParts)) -> CertificateRenewal {
        let mut parts = CertificateRenewalParts {
            config: self.store.config.clone(),
            secrets: Arc::new(PlainSecrets),
            authority: self.acme.client(),
            dns: Some(self.acme.cloudflare.records()),
            http: None,
            settings: settings(&[]),
            clock: Arc::clone(&self.store.clock) as _,
            log: Arc::clone(&self.store.log) as _,
            jitter: Jitter::fixed(0.0),
        };
        change(&mut parts);
        CertificateRenewal::new(parts)
    }

    pub(crate) async fn issued(&self) -> (CertificateRenewal, StoredCertificate) {
        let renewal = self.renewal();
        assert!(renewal.check_once().await.expect("checked"), "{:?}", self.store.logged());
        (renewal, self.certificate().await)
    }

    pub(crate) async fn certificate(&self) -> StoredCertificate {
        only(self.store.config.certificates().await.expect("the certificates are readable"))
    }

    pub(crate) async fn state(&self) -> AcmeRenewal {
        only(self.store.config.acme_renewals().await.expect("the renewals are readable"))
    }

    pub(crate) async fn error(&self) -> String {
        let state = self.state().await;
        assert_eq!(state.status, "failed");
        state.last_error.expect("a recorded error")
    }

    pub(crate) fn advise(&self, starts_in: time::Duration, ends_in: time::Duration) {
        let now = self.store.now();
        self.acme.authority.change(|rules| {
            rules.offers_renewal_info = true;
            rules.renewal_info = Some(renewal_window(now + starts_in, now + ends_in));
        });
    }

    pub(crate) fn orders(&self) -> usize {
        self.acme.authority.count("newOrder")
    }

    pub(crate) fn questions(&self) -> usize {
        self.acme.authority.count("renewalInfo")
    }
}

pub(crate) fn settings(values: &[(&str, &str)]) -> AcmeSettings {
    let basics = [("Acme:Enabled", "true"), ("Acme:Email", EMAIL), ("Acme:CloudflareApiToken", TOKEN)];
    let basics = basics.into_iter().filter(|(key, _)| values.iter().all(|(changed, _)| changed != key));
    let mut all = vec![("Hostname", HOST)];
    all.extend(basics.chain(values.iter().copied()).filter(|(_, value)| !value.is_empty()));
    AcmeSettings { propagation_delay: Duration::ZERO, ..valid(&all).acme }
}

pub(crate) fn settings_for(names: &[&str]) -> AcmeSettings {
    AcmeSettings { domains: owned(names), ..settings(&[]) }
}

pub(crate) fn challenges_of(store: &TestStore) -> Arc<HttpChallenges> {
    let (clock, log) = (Arc::clone(&store.clock) as _, Arc::clone(&store.log) as _);
    Arc::new(HttpChallenges::new(store.config.clone(), clock, log))
}

pub(crate) fn problem_asking_to_wait(status: u16, kind: &str, detail: &str, seconds: u64) -> String {
    problem(status, kind, detail).replacen("\r\n", &format!("\r\nRetry-After: {seconds}\r\n"), 1)
}
