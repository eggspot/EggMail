use eggmail_storage::records::OAuthClient;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::clients::{MAX_REDIRECT_URIS, OAuthClientParts};
use super::{Site, refuse};
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::{ApiError, ErrorCode};
use crate::security::api_keys::random_text;

const CLIENT_ID_PREFIX: &str = "egmc_";
const CLIENT_ID_BYTES: usize = 16;

#[derive(Deserialize)]
struct RegistrationRequest {
    client_name: Option<String>,
    redirect_uris: Option<Vec<String>>,
}

#[derive(Serialize)]
struct RegistrationAnswer<'a> {
    client_id: &'a str,
    client_id_issued_at: i64,
    client_name: &'a str,
    redirect_uris: &'a [String],
    grant_types: [&'static str; 2],
    response_types: [&'static str; 1],
    token_endpoint_auth_method: &'static str,
}

pub async fn register(call: Call) -> Answer {
    Site::of(&call.api)?;
    if !call.api.settings().mcp.allow_registration {
        return Err(ApiError::not_found("New applications cannot register themselves here."));
    }

    let request = match call.read::<RegistrationRequest>().await {
        Ok(request) => request,
        Err(error) if error.code == ErrorCode::ValidationFailed => {
            return refuse("invalid_client_metadata", "Send a JSON object with client_name and redirect_uris.");
        }
        Err(error) => return Err(error),
    };
    let parts = OAuthClientParts::of(request.client_name, request.redirect_uris.unwrap_or_default());
    let Some(OAuthClientParts { name, redirect_uris }) = parts else {
        let problem = format!(
            "Name 1 to {MAX_REDIRECT_URIS} redirect_uris: https addresses, http addresses of localhost, or addresses \
             of an app."
        );
        return refuse("invalid_redirect_uri", &problem);
    };
    call.api.new_client_limit.take(call.client.address, call.api.clock.monotonic())?;
    let client = OAuthClient {
        client_id: format!("{CLIENT_ID_PREFIX}{}", random_text::<CLIENT_ID_BYTES>()),
        name,
        redirect_uris,
        created_at: call.api.clock.now(),
    };
    call.api.storage.config.upsert_oauth_client(&client).await?;
    let answer = RegistrationAnswer {
        client_id: &client.client_id,
        client_id_issued_at: client.created_at.unix_timestamp(),
        client_name: &client.name,
        redirect_uris: &client.redirect_uris,
        grant_types: ["authorization_code", "refresh_token"],
        response_types: ["code"],
        token_endpoint_auth_method: "none",
    };
    Ok(answers::json(StatusCode::CREATED, &answer))
}
