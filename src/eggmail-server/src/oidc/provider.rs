use eggmail_http_client::Url;
use serde::Deserialize;

use super::OidcError;
use super::id_token::{ProviderKey, keys_of};

const DESCRIPTION_PATH: &str = "/.well-known/openid-configuration";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientAuthentication {
    Header,
    Form,
}

pub(super) struct Provider {
    pub(super) authorization_endpoint: Url,
    pub(super) token_endpoint: Url,
    pub(super) client_authentication: ClientAuthentication,
    pub(super) keys: Vec<ProviderKey>,
}

pub(super) struct Description {
    pub(super) keys_url: Url,
    authorization_endpoint: Url,
    token_endpoint: Url,
    client_authentication: ClientAuthentication,
}

#[derive(Deserialize)]
struct Document {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    jwks_uri: String,
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
}

pub(super) fn description_url(issuer: &str) -> Result<Url, OidcError> {
    let url = Url::parse(&format!("{}{DESCRIPTION_PATH}", issuer.trim_end_matches('/')));
    url.map_err(|_| OidcError::Unavailable("Oidc:Issuer is not an address".to_owned()))
}

impl Description {
    pub(super) fn parse(document: &[u8], issuer: &str) -> Result<Self, OidcError> {
        let document = serde_json::from_slice::<Document>(document)
            .map_err(|error| OidcError::Unavailable(format!("its description cannot be read: {error}")))?;
        if document.issuer != issuer {
            let problem = format!("it calls itself '{}', not '{issuer}' as in Oidc:Issuer", document.issuer);
            return Err(OidcError::Unavailable(problem));
        }

        let may_be_plain = issuer.starts_with("http://");
        let endpoint = |name: &str, address: &str| {
            let url = Url::parse(address).ok();
            let url = url.filter(|url| url.scheme() == "https" || (may_be_plain && url.scheme() == "http"));
            url.ok_or_else(|| OidcError::Unavailable(format!("its {name} is no https address")))
        };
        let methods = document.token_endpoint_auth_methods_supported;
        let takes_header =
            methods.is_none_or(|methods| methods.iter().any(|method| method == "client_secret_basic"));
        Ok(Self {
            keys_url: endpoint("jwks_uri", &document.jwks_uri)?,
            authorization_endpoint: endpoint("authorization_endpoint", &document.authorization_endpoint)?,
            token_endpoint: endpoint("token_endpoint", &document.token_endpoint)?,
            client_authentication: if takes_header { ClientAuthentication::Header } else { ClientAuthentication::Form },
        })
    }

    pub(super) fn with_keys(self, keys: &[u8]) -> Result<Provider, OidcError> {
        let keys = keys_of(keys);
        if keys.is_empty() {
            return Err(OidcError::Unavailable("it publishes no key this server can use".to_owned()));
        }

        Ok(Provider {
            authorization_endpoint: self.authorization_endpoint,
            token_endpoint: self.token_endpoint,
            client_authentication: self.client_authentication,
            keys,
        })
    }
}
