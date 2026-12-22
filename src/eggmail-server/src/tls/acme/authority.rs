use std::fmt::Debug;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_http_client::HttpClient;
use eggmail_tls::Certificate;
use instant_acme::{
    Account, AuthorizationState, AuthorizationStatus, CertificateIdentifier, ChallengeStatus, ExternalAccountKey,
    Identifier, NewAccount, NewOrder, Order, OrderState, OrderStatus, RenewalInfo,
};
use rcgen::{CertificateParams, DistinguishedName, KeyPair, PKCS_ECDSA_P256_SHA256};
use rustls::pki_types::PrivatePkcs8KeyDer;
use serde::Deserialize;
use zeroize::Zeroizing;

use super::LOG_SOURCE;
use super::error::{AcmeError, description_of, name_of};
use super::issued_chain;
use super::proof::ProofOfControl;
use super::transport::{AuthorityTransport, is_transport_failure};
use crate::tls::material::certificates_in;

#[cfg(test)]
mod tests;

const MAX_POLLS: u32 = 45;
const MAX_DOUBLINGS: u32 = 4;
const LONGEST_POLL: u32 = 15;
const MAX_ASKED_POLL: Duration = Duration::from_secs(10);
const EXTERNAL_ACCOUNT_REQUIRED: &str = "externalAccountRequired";
const REFUSED_REPLACEMENTS: [&str; 5] =
    ["alreadyReplaced", "malformed", "conflict", "unauthorized", "serverInternal"];
const NOT_FOUND: u16 = 404;
const SERVER_ERROR: u16 = 500;

#[derive(Debug, Clone, Copy)]
pub struct AuthorityTiming {
    pub first_poll: Duration,
    pub request_timeout: Duration,
}

impl Default for AuthorityTiming {
    fn default() -> Self {
        Self { first_poll: Duration::from_millis(200), request_timeout: Duration::from_secs(100) }
    }
}

pub struct ExternalAccount {
    pub key_id: String,
    pub key: Zeroizing<String>,
}

impl ExternalAccount {
    fn binding(&self) -> Result<ExternalAccountKey, AcmeError> {
        let text = self.key.trim().trim_end_matches('=').replace('+', "-").replace('/', "_");
        let key = URL_SAFE_NO_PAD.decode(text).map(Zeroizing::new).map_err(|_| {
            AcmeError::new("The key of the external account binding (Acme:EabHmacKey) is not base64url text.")
        })?;
        Ok(ExternalAccountKey::new(self.key_id.trim().to_owned(), &key))
    }
}

pub struct AuthorityAccount {
    pub url: String,
    pub key: Zeroizing<Vec<u8>>,
    account: Account,
    transport: AuthorityTransport,
}

#[derive(Clone, Copy)]
pub struct CertificateOrder<'a> {
    pub names: &'a [String],
    pub proof: ProofOfControl<'a>,
    pub replaced_chain: Option<&'a str>,
}

pub struct IssuedCertificate {
    pub leaf: Certificate,
    pub chain_pem: String,
    pub key: Zeroizing<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct RenewalSuggestion {
    pub info: RenewalInfo,
    pub ask_again_after: Option<Duration>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenewalDirectory {
    renewal_info: Option<String>,
}

pub struct CertificateAuthority {
    http: HttpClient,
    directory_url: String,
    timing: AuthorityTiming,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
}

impl CertificateAuthority {
    pub fn new(
        http: HttpClient,
        directory_url: String,
        timing: AuthorityTiming,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Self {
        Self { http, directory_url, timing, clock, log }
    }

    pub fn directory_url(&self) -> &str {
        &self.directory_url
    }

    pub async fn register(
        &self,
        email: Option<&str>,
        external: Option<&ExternalAccount>,
    ) -> Result<AuthorityAccount, AcmeError> {
        let transport = self.transport();
        let contact = email.map(|address| format!("mailto:{address}"));
        let contacts: Vec<&str> = contact.iter().map(String::as_str).collect();
        let request =
            NewAccount { contact: &contacts, terms_of_service_agreed: true, only_return_existing: false };
        let binding = external.map(ExternalAccount::binding).transpose()?;
        let created = Account::builder_with_http(Box::new(transport.clone()))
            .create(&request, self.directory_url.clone(), binding.as_ref())
            .await;
        let (account, credentials) = created.map_err(|error| match &error {
            instant_acme::Error::Api(problem) if name_of(problem) == Some(EXTERNAL_ACCOUNT_REQUIRED) => {
                AcmeError::new(
                    "This CA requires external account binding: set Acme:EabKeyId and Acme:EabHmacKey (or \
                     Acme:EabHmacKeyFile) to the key identifier and HMAC key its account page gives you.",
                )
            }
            _ => transport.explain(error),
        })?;
        let key = Zeroizing::new(credentials.private_key().secret_pkcs8_der().to_vec());
        Ok(AuthorityAccount { url: account.id().to_owned(), key, account, transport })
    }

    pub async fn restore(&self, url: String, key: Zeroizing<Vec<u8>>) -> Result<AuthorityAccount, AcmeError> {
        let transport = self.transport();
        let key_der = PrivatePkcs8KeyDer::from(key.as_slice());
        let account = Account::builder_with_http(Box::new(transport.clone()))
            .from_parts(url.clone(), key_der, self.directory_url.clone())
            .await
            .map_err(|error| transport.explain(error))?;
        Ok(AuthorityAccount { url, key, account, transport })
    }

    pub async fn renewal_suggestion(&self, chain_pem: &str) -> Result<Option<RenewalSuggestion>, AcmeError> {
        let transport = self.transport();
        let directory: RenewalDirectory = readable(&transport.get(&self.directory_url).await?)?;
        let Some(url) = directory.renewal_info else {
            return Ok(None);
        };
        let identifier = identifier_of(chain_pem)?;
        let answer = transport.get(&format!("{}/{identifier}", url.trim_end_matches('/'))).await?;
        Ok(Some(RenewalSuggestion { info: readable(&answer)?, ask_again_after: transport.last_wait() }))
    }

    pub async fn issue(
        &self,
        account: &AuthorityAccount,
        order: &CertificateOrder<'_>,
    ) -> Result<IssuedCertificate, AcmeError> {
        let mut published = Vec::new();
        let issued = self.fulfil(account, order, &mut published).await;
        for proof in &published {
            if let Err(error) = order.proof.withdraw(proof).await {
                let message = format!(
                    "the {} answer '{proof}' could not be removed ({error}); remove it by hand if it is still there",
                    order.proof.name()
                );
                self.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
            }
        }

        issued
    }

    async fn fulfil(
        &self,
        account: &AuthorityAccount,
        order: &CertificateOrder<'_>,
        published: &mut Vec<String>,
    ) -> Result<IssuedCertificate, AcmeError> {
        let mut placed = self.place(account, order).await?;
        self.publish_proofs(account, &mut placed, &order.proof, published).await?;
        self.have_proofs_checked(account, &mut placed, &order.proof).await?;
        let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256).map_err(|error| unusable_request(&error))?;
        let pem = self.collect(account, &mut placed, order.names, &key).await?;
        let chain = issued_chain::arrange(&pem, order.names, &key, self.clock.now(), &*self.log)?;
        Ok(IssuedCertificate {
            leaf: chain.leaf,
            chain_pem: chain.pem,
            key: Zeroizing::new(key.serialize_der()),
        })
    }

    async fn place(&self, account: &AuthorityAccount, order: &CertificateOrder<'_>) -> Result<Order, AcmeError> {
        let identifiers: Vec<_> = order.names.iter().cloned().map(Identifier::Dns).collect();
        if let Some(replaced) = order.replaced_chain.and_then(|chain| identifier_of(chain).ok()) {
            match account.account.new_order(&NewOrder::new(&identifiers).replaces(replaced)).await {
                Ok(placed) => return Ok(placed),
                Err(error) if is_refused_replacement(&error) => {
                    let message = format!("the CA refused the replaces link ({error}); ordering without it");
                    self.log.write(LogLevel::Debug, LOG_SOURCE, &message, None);
                }
                Err(error) => return Err(account.transport.explain(error)),
            }
        }

        let placed = account.account.new_order(&NewOrder::new(&identifiers)).await;
        placed.map_err(|error| account.transport.explain(error))
    }

    async fn publish_proofs(
        &self,
        account: &AuthorityAccount,
        placed: &mut Order,
        proof: &ProofOfControl<'_>,
        published: &mut Vec<String>,
    ) -> Result<(), AcmeError> {
        let mut authorizations = placed.authorizations();
        while let Some(authorization) = authorizations.next().await {
            let mut authorization = authorization.map_err(|error| account.transport.explain(error))?;
            let host = host_of(&authorization);
            match authorization.status {
                AuthorizationStatus::Valid => continue,
                AuthorizationStatus::Pending => {}
                status => {
                    return Err(AcmeError::new(format!("Authorization for {host} is {status:?}, not pending")));
                }
            }

            if authorization.wildcard && matches!(proof, ProofOfControl::Http { .. }) {
                return Err(AcmeError::new(format!(
                    "The order includes the wildcard name *.{host}, which only DNS-01 can prove: set \
                     Acme:CloudflareApiToken (DNS-01 with Cloudflare) or remove the wildcard."
                )));
            }

            let challenge = authorization.challenge(proof.challenge_type());
            let challenge = challenge.ok_or_else(|| proof.missing_challenge(&host))?;
            published.push(proof.publish(&host, &challenge.token, &challenge.key_authorization()).await?);
        }

        if !published.is_empty() {
            tokio::time::sleep(proof.settling_time()).await;
        }

        Ok(())
    }

    async fn have_proofs_checked(
        &self,
        account: &AuthorityAccount,
        placed: &mut Order,
        proof: &ProofOfControl<'_>,
    ) -> Result<(), AcmeError> {
        let mut authorizations = placed.authorizations();
        while let Some(authorization) = authorizations.next().await {
            let mut authorization = authorization.map_err(|error| account.transport.explain(error))?;
            if authorization.status == AuthorizationStatus::Pending
                && let Some(mut challenge) = authorization.challenge(proof.challenge_type())
                && challenge.status == ChallengeStatus::Pending
            {
                challenge.set_ready().await.map_err(|error| account.transport.explain(error))?;
            }
        }

        let mut authorizations = placed.authorizations();
        while let Some(authorization) = authorizations.next().await {
            let mut authorization = authorization.map_err(|error| account.transport.explain(error))?;
            let mut poll = 0;
            while authorization.status != AuthorizationStatus::Valid {
                let state = authorization.refresh().await.map_err(|error| account.transport.explain(error))?;
                check_progress(state, poll, proof)?;
                if state.status != AuthorizationStatus::Valid {
                    tokio::time::sleep(delay_after(poll, self.timing.first_poll, None)).await;
                }

                poll += 1;
            }
        }

        Ok(())
    }

    async fn collect(
        &self,
        account: &AuthorityAccount,
        placed: &mut Order,
        names: &[String],
        key: &KeyPair,
    ) -> Result<String, AcmeError> {
        let explain = |error| account.transport.explain(error);
        placed.refresh().await.map_err(explain)?;
        self.wait_while(account, placed, &[OrderStatus::Pending]).await?;
        if placed.state().status != OrderStatus::Ready {
            return Err(order_problem(placed.state(), "before it was finalized"));
        }

        let mut params = CertificateParams::new(names).map_err(|error| unusable_request(&error))?;
        params.distinguished_name = DistinguishedName::new();
        let request = params.serialize_request(key).map_err(|error| unusable_request(&error))?;
        placed.finalize_csr(request.der()).await.map_err(explain)?;
        self.wait_while(account, placed, &[OrderStatus::Pending, OrderStatus::Processing]).await?;
        if placed.state().status != OrderStatus::Valid {
            return Err(order_problem(placed.state(), "after it was finalized"));
        }

        let certificate = placed.certificate().await.map_err(explain)?;
        certificate.ok_or_else(|| order_problem(placed.state(), "after it was finalized"))
    }

    async fn wait_while(
        &self,
        account: &AuthorityAccount,
        placed: &mut Order,
        unsettled: &[OrderStatus],
    ) -> Result<(), AcmeError> {
        for poll in 0..MAX_POLLS {
            if !unsettled.contains(&placed.state().status) {
                break;
            }

            tokio::time::sleep(delay_after(poll, self.timing.first_poll, account.transport.last_wait())).await;
            placed.refresh().await.map_err(|error| account.transport.explain(error))?;
        }

        Ok(())
    }

    fn transport(&self) -> AuthorityTransport {
        AuthorityTransport::new(self.http.clone(), self.timing.request_timeout)
    }
}

fn delay_after(poll: u32, first_poll: Duration, asked: Option<Duration>) -> Duration {
    let usual = first_poll * (1 << poll.min(MAX_DOUBLINGS)).min(LONGEST_POLL);
    asked.map_or(usual, |asked| asked.min(MAX_ASKED_POLL).max(usual))
}

fn host_of(state: &AuthorizationState) -> String {
    state.identifier().identifier.authorized(false).to_string()
}

fn check_progress(state: &AuthorizationState, poll: u32, proof: &ProofOfControl<'_>) -> Result<(), AcmeError> {
    let host = host_of(state);
    match state.status {
        AuthorizationStatus::Valid => Ok(()),
        AuthorizationStatus::Pending if poll < MAX_POLLS => Ok(()),
        AuthorizationStatus::Pending => {
            Err(AcmeError::new(format!("Authorization for {host} is still Pending after {MAX_POLLS} checks")))
        }
        status => {
            let error = state.challenges.iter().find_map(|challenge| challenge.error.as_ref());
            let detail = error.map(|problem| format!(": {}", description_of(problem))).unwrap_or_default();
            Err(AcmeError::new(format!("Authorization for {host} ended as {status:?}{detail}{}", proof.hint(&host))))
        }
    }
}

fn order_problem(state: &OrderState, when: &str) -> AcmeError {
    let detail = state.error.as_ref().map(|problem| format!(": {}", description_of(problem))).unwrap_or_default();
    AcmeError::new(match state.status {
        OrderStatus::Invalid => format!("The CA marked the order invalid {when}{detail}"),
        status @ (OrderStatus::Pending | OrderStatus::Processing) => {
            format!("The order is still {status:?} {when} after {MAX_POLLS} checks{detail}")
        }
        status => format!("The order is still {status:?} {when}{detail}"),
    })
}

fn is_refused_replacement(error: &instant_acme::Error) -> bool {
    match error {
        instant_acme::Error::Api(problem) => {
            problem.status.is_some_and(|status| status == NOT_FOUND || status >= SERVER_ERROR)
                || name_of(problem).is_some_and(|name| REFUSED_REPLACEMENTS.contains(&name))
        }
        instant_acme::Error::Unsupported(_) => true,
        instant_acme::Error::Other(cause) => !is_transport_failure(&**cause),
        _ => false,
    }
}

fn identifier_of(chain_pem: &str) -> Result<CertificateIdentifier<'static>, AcmeError> {
    let certificates = certificates_in(chain_pem)?;
    let leaf = certificates.first().ok_or_else(|| AcmeError::new("The stored certificate chain is empty."))?;
    let identifier = CertificateIdentifier::try_from(leaf)
        .map_err(|error| AcmeError::new(format!("The certificate has no renewal identifier: {error}")))?;
    Ok(identifier.into_owned())
}

fn readable<T: for<'a> Deserialize<'a>>(answer: &[u8]) -> Result<T, AcmeError> {
    serde_json::from_slice(answer).map_err(|error| {
        AcmeError::temporary(format!("The ACME server sent an answer this client cannot read ({error})."))
    })
}

fn unusable_request(error: &dyn Debug) -> AcmeError {
    AcmeError::new(format!("The certificate request cannot be written: {error:?}"))
}
