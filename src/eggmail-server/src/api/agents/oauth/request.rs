use eggmail_storage::records::OAuthClient;
use url::Url;

use super::Site;
use super::clients::{ClientProblem, client_of, is_same_redirect, is_usable_redirect};
use crate::api::call::Call;
use crate::api::errors::ApiError;

const LONGEST_QUERY: usize = 6000;
const CHALLENGE_LENGTH: usize = 43;

pub struct AuthorizationRequest {
    pub site: Site,
    pub client: OAuthClient,
    pub redirect_uri: String,
    pub code_challenge: String,
    state: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestProblem {
    UnknownClient,
    ClientUnavailable,
    UnknownReturnAddress,
    Invalid,
}

impl RequestProblem {
    pub fn name(self) -> &'static str {
        match self {
            Self::UnknownClient => "unknown_client",
            Self::ClientUnavailable => "client_unavailable",
            Self::UnknownReturnAddress => "unknown_return_address",
            Self::Invalid => "invalid_request",
        }
    }
}

impl From<ClientProblem> for RequestProblem {
    fn from(problem: ClientProblem) -> Self {
        match problem {
            ClientProblem::Unknown => Self::UnknownClient,
            ClientProblem::Unavailable => Self::ClientUnavailable,
        }
    }
}

impl AuthorizationRequest {
    pub async fn read(call: &Call) -> Result<Result<Self, RequestProblem>, ApiError> {
        let site = Site::of(&call.api)?;
        if call.parts.uri.query().is_none_or(|query| query.len() > LONGEST_QUERY) {
            return Ok(Err(RequestProblem::Invalid));
        }

        let query = call.query();
        let Some(client_id) = query.value("client_id") else {
            return Ok(Err(RequestProblem::UnknownClient));
        };
        let client = match client_of(&call.api, client_id, call.client.address).await? {
            Ok(client) => client,
            Err(problem) => return Ok(Err(problem.into())),
        };
        let is_registered = |asked: &&str| {
            is_usable_redirect(asked) && client.redirect_uris.iter().any(|known| is_same_redirect(known, asked))
        };
        let Some(redirect_uri) = query.value("redirect_uri").filter(is_registered) else {
            return Ok(Err(RequestProblem::UnknownReturnAddress));
        };
        let is_code_with_proof = query.value("response_type") == Some("code")
            && query.value("code_challenge_method") == Some("S256")
            && site.is_resource(query.value("resource"));
        let is_challenge = |challenge: &&str| {
            let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
            challenge.len() == CHALLENGE_LENGTH && challenge.bytes().all(is_allowed)
        };
        let challenge = query.value("code_challenge").filter(is_challenge).filter(|_| is_code_with_proof);
        let Some(code_challenge) = challenge.map(str::to_owned) else {
            return Ok(Err(RequestProblem::Invalid));
        };
        let (redirect_uri, state) = (redirect_uri.to_owned(), query.value("state").map(str::to_owned));
        Ok(Ok(Self { site, client, redirect_uri, code_challenge, state }))
    }

    pub fn return_with(&self, name: &str, value: &str) -> Result<String, ApiError> {
        let mut url = Url::parse(&self.redirect_uri).map_err(ApiError::failed)?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair(name, value);
            if let Some(state) = &self.state {
                pairs.append_pair("state", state);
            }

            pairs.append_pair("iss", &self.site.origin);
        }

        Ok(url.into())
    }
}
