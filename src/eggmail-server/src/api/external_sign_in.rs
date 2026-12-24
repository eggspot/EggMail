use std::sync::Arc;

use eggmail_core::log::LogLevel;
use eggmail_storage::records::{DashboardUser, DomainStatus, ExternalLogin, IdentityProvider};
use http::{HeaderValue, StatusCode, header};
use serde::Serialize;
use uuid::Uuid;

use super::LOG_SOURCE;
use super::answers::{self, Answer};
use super::authentication::SIGNED_IN_ELSEWHERE;
use super::call::Call;
use super::errors::ApiError;
use super::sessions::{AttemptCookie, SESSION_COOKIE, SignInOrigin, SignInResult, cookie_value, note_sign_in};
use crate::oidc::attempt::{LocalPage, SignInAttempt};
use crate::oidc::{OidcClient, OidcError, SignedInPerson};

const ATTEMPT_COOKIE: AttemptCookie = AttemptCookie { name: "eggmail_sign_in", path: "/session/oidc" };
const PAGE: &str = "returnTo";
const COMPANY: &str = "company";
const LONGEST_ADDRESS: usize = 320;
const REMEMBER: &str = "remember";
const PROBLEM: &str = "signInError";

#[derive(Serialize)]
struct CompanySignIn {
    name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignInProblem {
    Expired,
    Declined,
    Refused,
    Unavailable,
    TooManyAttempts,
    NotLinked,
    Disabled,
}

impl SignInProblem {
    fn name(self) -> &'static str {
        match self {
            Self::Expired => "expired",
            Self::Declined => "declined",
            Self::Refused => "refused",
            Self::Unavailable => "unavailable",
            Self::TooManyAttempts => "too_many_attempts",
            Self::NotLinked => "not_linked",
            Self::Disabled => "disabled",
        }
    }

    fn of(error: &OidcError) -> Self {
        match error {
            OidcError::Unavailable(_) => Self::Unavailable,
            OidcError::Refused(_) => Self::Refused,
        }
    }
}

pub async fn start(call: Call) -> Answer {
    let mut query = call.query();
    let address = query.text(COMPANY, LONGEST_ADDRESS);
    let asked = query.value(PAGE).map(LocalPage::parse);
    let page = match asked {
        None => LocalPage::default(),
        Some(page) => page.ok_or_else(|| ApiError::invalid(PAGE, "Must be the path of a page of this server."))?,
    };
    let wants_to_stay = query.flag(REMEMBER).unwrap_or(false);
    query.check()?;
    let company = match &address {
        Some(address) => Some(company_of(&call, address).await?.ok_or_else(not_set_up)?.tenant_id),
        None => None,
    };
    let client = client_of(&call, company).await?;
    let attempt = SignInAttempt::new(page, wants_to_stay, company);
    match client.authorization_url(&attempt).await {
        Ok(url) => {
            let cookie = call.api.sessions.attempt_cookie(call.client, ATTEMPT_COOKIE, &attempt.to_cookie());
            redirect(url.as_str(), vec![cookie])
        }
        Err(error) => {
            warn(&call, &error);
            redirect(&attempt.page().with_query(PROBLEM, SignInProblem::of(&error).name()), Vec::new())
        }
    }
}

pub async fn finish(call: Call) -> Answer {
    let sessions = &call.api.sessions;
    let forgotten = sessions.attempt_cookie(call.client, ATTEMPT_COOKIE, "");
    let attempt = cookie_value(call.headers(), ATTEMPT_COOKIE.name).and_then(SignInAttempt::of_cookie);
    let page = attempt.as_ref().map(|attempt| attempt.page().clone()).unwrap_or_default();
    let wants_to_stay = attempt.as_ref().is_some_and(SignInAttempt::wants_to_stay);
    let signed_in = match attempt {
        Some(attempt) => {
            let client = client_of(&call, attempt.company()).await?;
            user_of(&call, &client, &attempt).await?
        }
        None => Err(SignInProblem::Expired),
    };
    let user = match signed_in {
        Ok(user) => user,
        Err(problem) => return redirect(&page.with_query(PROBLEM, problem.name()), vec![forgotten]),
    };
    let previous = cookie_value(call.headers(), SESSION_COOKIE);
    let origin = SignInOrigin::of(&call, SIGNED_IN_ELSEWHERE);
    match sessions.open(&user, previous, wants_to_stay, &origin).await? {
        Some(session) => {
            note_sign_in(&call, Some(&user), &user.user_name, SignInResult::Done(SIGNED_IN_ELSEWHERE)).await;
            redirect(page.as_str(), vec![forgotten, sessions.cookie_of(call.client, &session)])
        }
        None => redirect(&page.with_query(PROBLEM, SignInProblem::Expired.name()), vec![forgotten]),
    }
}

fn not_set_up() -> ApiError {
    ApiError::not_found("Signing in through another service is not set up.")
}

async fn client_of(call: &Call, company: Option<Uuid>) -> Result<Arc<OidcClient>, ApiError> {
    match company {
        None => call.api.oidc.clone().ok_or_else(not_set_up),
        Some(tenant_id) => call.api.company_providers.client_of(tenant_id).await?.ok_or_else(not_set_up),
    }
}

async fn company_of(call: &Call, address: &str) -> Result<Option<IdentityProvider>, ApiError> {
    let config = &call.api.storage.config;
    let domain = address.rsplit('@').next().unwrap_or_default().trim().to_lowercase();
    let Some(domain) = config.find_domain(&domain).await?.filter(|domain| domain.status == DomainStatus::Verified)
    else {
        return Ok(None);
    };
    let provider = config.identity_provider(domain.tenant_id).await?;
    Ok(provider.filter(|provider| provider.enabled))
}

pub async fn find_company(call: Call) -> Answer {
    let mut query = call.query();
    let address = query.text("address", LONGEST_ADDRESS).unwrap_or_default();
    query.check()?;
    match company_of(&call, &address).await? {
        Some(provider) => answers::ok(&CompanySignIn { name: provider.name }),
        None => Err(ApiError::not_found("This company signs in with a password here.")),
    }
}

async fn user_of(
    call: &Call,
    client: &OidcClient,
    attempt: &SignInAttempt,
) -> Result<Result<DashboardUser, SignInProblem>, ApiError> {
    let query = call.query();
    let is_of_attempt = query.value("state").is_some_and(|state| attempt.is_state(state));
    if !is_of_attempt || query.value("iss").is_some_and(|issuer| !client.is_issuer(issuer)) {
        return Ok(Err(SignInProblem::Expired));
    }

    let Some(code) = query.value("code") else {
        return Ok(Err(SignInProblem::Declined));
    };
    let (throttle, address) = (&call.api.throttle, call.client.address.to_string());
    if throttle.check(&[&address]).await.is_locked_out() {
        return Ok(Err(SignInProblem::TooManyAttempts));
    }

    let person = match client.person_of(code, attempt).await {
        Ok(person) => person,
        Err(error) => {
            warn(call, &error);
            if matches!(error, OidcError::Refused(_)) {
                throttle.record_failure(&[&address]).await;
            }

            return Ok(Err(SignInProblem::of(&error)));
        }
    };
    let config = &call.api.storage.config;
    let user = match config.find_external_login(client.provider_name(), &person.subject).await? {
        Some(login) => config.dashboard_user(login.user_id).await?,
        None => match attempt.company() {
            Some(tenant_id) => linked_by_address(call, tenant_id, client.provider_name(), &person).await?,
            None => None,
        },
    };
    let user = user.filter(|user| attempt.company().is_none_or(|tenant_id| user.tenant_id == Some(tenant_id)));
    let Some(user) = user else {
        return Ok(Err(SignInProblem::NotLinked));
    };
    let may_sign_in = call.api.sessions.may_sign_in(&user).await?;
    Ok(if may_sign_in { Ok(user) } else { Err(SignInProblem::Disabled) })
}

async fn linked_by_address(
    call: &Call,
    tenant_id: Uuid,
    provider_name: &str,
    person: &SignedInPerson,
) -> Result<Option<DashboardUser>, ApiError> {
    let config = &call.api.storage.config;
    let provider = config.identity_provider(tenant_id).await?;
    let Some(address) =
        person.address.as_deref().filter(|_| provider.is_some_and(|provider| provider.links_by_address))
    else {
        return Ok(None);
    };
    let domain = address.rsplit('@').next().unwrap_or_default();
    let domain = config.find_domain(domain).await?;
    if domain.is_none_or(|domain| domain.tenant_id != tenant_id || domain.status != DomainStatus::Verified) {
        return Ok(None);
    }

    let user = config.find_dashboard_user(address).await?.filter(|user| user.tenant_id == Some(tenant_id));
    let Some(user) = user else {
        return Ok(None);
    };
    if config.external_logins(user.id).await?.iter().any(|login| login.provider == provider_name) {
        return Ok(None);
    }

    let login = ExternalLogin {
        provider: provider_name.to_owned(),
        subject: person.subject.clone(),
        user_id: user.id,
        created_at: call.api.clock.now(),
    };
    config.replace_external_login(&login).await?;
    Ok(Some(user))
}

fn warn(call: &Call, error: &OidcError) {
    call.api.log.write(LogLevel::Warning, LOG_SOURCE, "a sign-in through another service failed", Some(error));
}

pub fn redirect(location: &str, cookies: Vec<HeaderValue>) -> Answer {
    let mut answer = answers::no_content()?;
    *answer.status_mut() = StatusCode::FOUND;
    let headers = answer.headers_mut();
    headers.insert(header::LOCATION, HeaderValue::try_from(location).map_err(ApiError::failed)?);
    for cookie in cookies {
        headers.append(header::SET_COOKIE, cookie);
    }

    Ok(answer)
}
