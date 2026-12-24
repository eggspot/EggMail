use serde::Serialize;

use super::{SCOPE, Site};
use crate::api::answers::{self, Answer};
use crate::api::call::Call;

pub const RESOURCE_METADATA_PATH: &str = "/.well-known/oauth-protected-resource/mcp";

#[derive(Serialize)]
struct ResourceAnswer {
    resource: String,
    authorization_servers: [String; 1],
    scopes_supported: [&'static str; 1],
    bearer_methods_supported: [&'static str; 1],
    resource_name: &'static str,
}

#[derive(Serialize)]
struct ServerAnswer {
    authorization_endpoint: String,
    token_endpoint: String,
    revocation_endpoint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    registration_endpoint: Option<String>,
    issuer: String,
    scopes_supported: [&'static str; 1],
    response_types_supported: [&'static str; 1],
    response_modes_supported: [&'static str; 1],
    grant_types_supported: [&'static str; 2],
    code_challenge_methods_supported: [&'static str; 1],
    token_endpoint_auth_methods_supported: [&'static str; 1],
    revocation_endpoint_auth_methods_supported: [&'static str; 1],
    authorization_response_iss_parameter_supported: bool,
    client_id_metadata_document_supported: bool,
}

pub async fn of_resource(call: Call) -> Answer {
    let site = Site::of(&call.api)?;
    answers::ok(&ResourceAnswer {
        resource: site.mcp_url,
        authorization_servers: [site.origin],
        scopes_supported: [SCOPE],
        bearer_methods_supported: ["header"],
        resource_name: "EggMail",
    })
}

pub async fn of_server(call: Call) -> Answer {
    let Site { origin, .. } = Site::of(&call.api)?;
    let registers = call.api.settings().mcp.allow_registration;
    answers::ok(&ServerAnswer {
        authorization_endpoint: format!("{origin}/oauth/authorize"),
        token_endpoint: format!("{origin}/oauth/token"),
        revocation_endpoint: format!("{origin}/oauth/revoke"),
        registration_endpoint: registers.then(|| format!("{origin}/oauth/register")),
        issuer: origin,
        scopes_supported: [SCOPE],
        response_types_supported: ["code"],
        response_modes_supported: ["query"],
        grant_types_supported: ["authorization_code", "refresh_token"],
        code_challenge_methods_supported: ["S256"],
        token_endpoint_auth_methods_supported: ["none"],
        revocation_endpoint_auth_methods_supported: ["none"],
        authorization_response_iss_parameter_supported: true,
        client_id_metadata_document_supported: true,
    })
}
