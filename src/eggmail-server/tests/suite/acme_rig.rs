use std::sync::Arc;
use std::time::Duration;

use eggmail_server::tls::acme::authority::{
    AuthorityTiming, CertificateAuthority, CertificateOrder, IssuedCertificate,
};
use eggmail_server::tls::acme::cloudflare::CloudflareRecords;
use eggmail_server::tls::acme::error::AcmeError;
use eggmail_server::tls::acme::proof::ProofOfControl;
use eggmail_testkit::{ManualClock, RecordedLog};

use crate::fake_cloudflare::{FakeCloudflare, http_client};
use crate::mock_authority::MockAuthority;
use crate::stores::{START, lines_of};

pub(crate) const ZONE: &str = "service.example";
pub(crate) const HOST: &str = "mx.service.example";
pub(crate) const EMAIL: &str = "ops@service.example";
pub(crate) const TIMING: AuthorityTiming =
    AuthorityTiming { first_poll: Duration::from_millis(1), request_timeout: Duration::from_secs(2) };

pub(crate) struct AcmeRig {
    pub(crate) authority: MockAuthority,
    pub(crate) cloudflare: FakeCloudflare,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) log: Arc<RecordedLog>,
}

impl AcmeRig {
    pub(crate) async fn start() -> Self {
        Self::sharing(Arc::new(ManualClock::starting_at(START)), Arc::default()).await
    }

    pub(crate) async fn sharing(clock: Arc<ManualClock>, log: Arc<RecordedLog>) -> Self {
        let cloudflare = FakeCloudflare::with_zone(ZONE).await;
        let authority = MockAuthority::start(Arc::clone(&clock)).await;
        authority.validate_dns_with(cloudflare.resolver());
        Self { authority, cloudflare, clock, log }
    }

    pub(crate) fn client(&self) -> CertificateAuthority {
        self.client_with(TIMING)
    }

    pub(crate) fn client_with(&self, timing: AuthorityTiming) -> CertificateAuthority {
        let (clock, log) = (Arc::clone(&self.clock) as _, Arc::clone(&self.log) as _);
        CertificateAuthority::new(http_client(), self.authority.directory_url(), timing, clock, log)
    }

    pub(crate) async fn issue(&self, names: &[&str]) -> Result<IssuedCertificate, AcmeError> {
        self.issue_with(names, &self.cloudflare.records()).await
    }

    pub(crate) async fn issue_with(
        &self,
        names: &[&str],
        records: &CloudflareRecords,
    ) -> Result<IssuedCertificate, AcmeError> {
        self.issue_proving(names, dns_proof(records), None).await
    }

    pub(crate) async fn issue_proving(
        &self,
        names: &[&str],
        proof: ProofOfControl<'_>,
        replaced_chain: Option<&str>,
    ) -> Result<IssuedCertificate, AcmeError> {
        let client = self.client();
        let account = client.register(Some(EMAIL), None).await?;
        client.issue(&account, &CertificateOrder { names: &owned(names), proof, replaced_chain }).await
    }

    pub(crate) async fn refused(&self, names: &[&str]) -> AcmeError {
        self.issue(names).await.err().expect("the order fails")
    }

    pub(crate) fn logged(&self) -> Vec<String> {
        lines_of(&self.log)
    }
}

pub(crate) fn dns_proof(records: &CloudflareRecords) -> ProofOfControl<'_> {
    ProofOfControl::Dns { records, propagation_delay: Duration::ZERO }
}

pub(crate) fn owned(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}
