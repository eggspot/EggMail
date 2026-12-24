use std::time::Duration;

use instant_acme::{ChallengeType, KeyAuthorization};

use super::cloudflare::CloudflareRecords;
use super::error::AcmeError;
use super::http_challenges::HttpChallenges;

#[derive(Clone, Copy)]
pub enum ProofOfControl<'a> {
    Dns { records: &'a CloudflareRecords, propagation_delay: Duration },
    Http { challenges: &'a HttpChallenges, certificate_name: &'a str },
}

impl ProofOfControl<'_> {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Dns { .. } => "DNS-01",
            Self::Http { .. } => "HTTP-01",
        }
    }

    pub(super) fn challenge_type(&self) -> ChallengeType {
        match self {
            Self::Dns { .. } => ChallengeType::Dns01,
            Self::Http { .. } => ChallengeType::Http01,
        }
    }

    pub(super) fn settling_time(&self) -> Duration {
        match self {
            Self::Dns { propagation_delay, .. } => *propagation_delay,
            Self::Http { .. } => Duration::ZERO,
        }
    }

    pub(super) fn missing_challenge(&self, host: &str) -> AcmeError {
        AcmeError::new(match self {
            Self::Dns { .. } => format!("The CA offers no dns-01 challenge for {host}."),
            Self::Http { .. } => {
                format!("The CA offers no http-01 challenge for {host}; use DNS-01 (Acme:CloudflareApiToken).")
            }
        })
    }

    pub(super) fn hint(&self, host: &str) -> String {
        match self {
            Self::Dns { .. } => String::new(),
            Self::Http { .. } => format!(
                " (HTTP-01: the CA connects to port 80 of {host}; check that its DNS record points to this server and \
                 that port 80 reaches Acme:Http01ListenPort)"
            ),
        }
    }

    pub(super) async fn publish(
        &self,
        host: &str,
        token: &str,
        answer: &KeyAuthorization,
    ) -> Result<String, AcmeError> {
        match self {
            Self::Dns { records, .. } => records.create(&format!("_acme-challenge.{host}"), &answer.dns_value()).await,
            Self::Http { challenges, certificate_name } => {
                challenges.publish(certificate_name, token, answer.as_str()).await?;
                Ok(token.to_owned())
            }
        }
    }

    pub(super) async fn withdraw(&self, published: &str) -> Result<(), AcmeError> {
        match self {
            Self::Dns { records, .. } => records.delete(published).await,
            Self::Http { challenges, certificate_name } => challenges.remove(certificate_name, published).await,
        }
    }
}
