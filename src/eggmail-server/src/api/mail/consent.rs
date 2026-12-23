use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::records::OAuthCode;
use serde::{Deserialize, Serialize};

use super::agents::{ClientAnswer, GrantRequest};
use crate::api::agents::oauth::request::{AuthorizationRequest, RequestProblem};
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::security::api_keys::{digest_of, random_text};

const CODE_LASTS: Duration = Duration::from_mins(5);
const CODE_BYTES: usize = 32;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConsentAnswer {
    client: ClientAnswer,
    returns_to: String,
    mailboxes: Vec<MailboxToChoose>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MailboxToChoose {
    id: String,
    address: String,
    display_name: String,
    permission: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Decision {
    Allow,
    Deny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionRequest {
    decision: Decision,
    grant: Option<GrantRequest>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DecidedAnswer {
    redirect_to: String,
}

async fn asked(call: &Call) -> Result<AuthorizationRequest, ApiError> {
    AuthorizationRequest::read(call).await?.map_err(|problem| {
        let detail = match problem {
            RequestProblem::UnknownClient => "This server does not know the application that asks.",
            RequestProblem::ClientUnavailable => "The description of the application could not be read. Try again.",
            RequestProblem::UnknownReturnAddress => "The application wants to return to an address it has not named.",
            RequestProblem::Invalid => "The application asked in a way this server does not understand.",
        };
        ApiError::invalid("$", detail).reason(problem.name())
    })
}

pub async fn show(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    let request = asked(&call).await?;
    let memberships = call.api.storage.config.mailboxes_of_user(person.user_id).await?;
    let own = memberships.into_iter().filter(|membership| membership.mailbox.tenant_id == person.tenant.id);
    let mailboxes = own.map(|membership| MailboxToChoose {
        id: ids::compact(membership.mailbox.id),
        address: membership.mailbox.address,
        display_name: membership.mailbox.display_name,
        permission: membership.permission.name(),
    });
    answers::ok(&ConsentAnswer {
        returns_to: request.redirect_uri,
        client: ClientAnswer::of(request.client),
        mailboxes: mailboxes.collect(),
    })
}

pub async fn decide(call: Call) -> Answer {
    let person = call.person_signed_in().await?;
    let request = asked(&call).await?;
    let DecisionRequest { decision, grant } = call.read().await?;
    if decision == Decision::Deny {
        return answers::ok(&DecidedAnswer { redirect_to: request.return_with("error", "access_denied")? });
    }

    let grant = grant.ok_or_else(|| ApiError::invalid("grant", "Say what the application may do."))?;
    let mut connection = grant.new_connection(&call.api, &person).await?;
    connection.client_id = Some(request.client.client_id.clone());
    let code = random_text::<CODE_BYTES>();
    let stored = OAuthCode {
        code_hash: digest_of(&code),
        agent_connection_id: connection.id,
        client_id: request.client.client_id.clone(),
        redirect_uri: request.redirect_uri.clone(),
        code_challenge: request.code_challenge.clone(),
        resource: request.site.mcp_url.clone(),
        expires_at: call.api.clock.now() + CODE_LASTS,
    };
    call.api.storage.config.add_oauth_code(&connection, &stored).await?;
    answers::ok(&DecidedAnswer { redirect_to: request.return_with("code", &code)? })
}
