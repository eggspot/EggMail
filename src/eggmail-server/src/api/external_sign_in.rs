use eggmail_core::log::LogLevel;
use eggmail_storage::records::DashboardUser;
use http::{HeaderValue, StatusCode, header};

use super::LOG_SOURCE;
use super::answers::{self, Answer};
use super::call::Call;
use super::errors::ApiError;
use super::sessions::{AttemptCookie, SESSION_COOKIE, cookie_value};
use crate::oidc::attempt::{LocalPage, SignInAttempt};
use crate::oidc::{OidcClient, OidcError};

const ATTEMPT_COOKIE: AttemptCookie = AttemptCookie { name: "eggmail_sign_in", path: "/session/oidc" };
const PAGE: &str = "returnTo";
const REMEMBER: &str = "remember";
const PROBLEM: &str = "signInError";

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
    let client = client_of(&call)?;
    let mut query = call.query();
    let asked = query.value(PAGE).map(LocalPage::parse);
    let page = match asked {
        None => LocalPage::default(),
        Some(page) => page.ok_or_else(|| ApiError::invalid(PAGE, "Must be the path of a page of this server."))?,
    };
    let wants_to_stay = query.flag(REMEMBER).unwrap_or(false);
    query.check()?;
    let attempt = SignInAttempt::new(page, wants_to_stay);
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
    let client = client_of(&call)?;
    let sessions = &call.api.sessions;
    let forgotten = sessions.attempt_cookie(call.client, ATTEMPT_COOKIE, "");
    let attempt = cookie_value(call.headers(), ATTEMPT_COOKIE.name).and_then(SignInAttempt::of_cookie);
    let page = attempt.as_ref().map(|attempt| attempt.page().clone()).unwrap_or_default();
    let wants_to_stay = attempt.as_ref().is_some_and(SignInAttempt::wants_to_stay);
    let signed_in = match attempt {
        Some(attempt) => user_of(&call, client, &attempt).await?,
        None => Err(SignInProblem::Expired),
    };
    let user = match signed_in {
        Ok(user) => user,
        Err(problem) => return redirect(&page.with_query(PROBLEM, problem.name()), vec![forgotten]),
    };
    let previous = cookie_value(call.headers(), SESSION_COOKIE);
    let origin = SignInOrigin::of(&call, SIGNED_IN_ELSEWHERE);
    match sessions.open(&user, previous, wants_to_stay, &origin).await? {
        Some(session) => redirect(page.as_str(), vec![forgotten, sessions.cookie_of(call.client, &session)]),
        None => redirect(&page.with_query(PROBLEM, SignInProblem::Expired.name()), vec![forgotten]),
    }
}

fn client_of(call: &Call) -> Result<&OidcClient, ApiError> {
    let client = call.api.oidc.as_deref();
    client.ok_or_else(|| ApiError::not_found("Signing in through another service is not set up."))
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

    let subject = match client.subject_of(code, attempt).await {
        Ok(subject) => subject,
        Err(error) => {
            warn(call, &error);
            if matches!(error, OidcError::Refused(_)) {
                throttle.record_failure(&[&address]).await;
            }

            return Ok(Err(SignInProblem::of(&error)));
        }
    };
    let config = &call.api.storage.config;
    let user = match config.find_external_login(client.provider_name(), &subject).await? {
        Some(login) => config.dashboard_user(login.user_id).await?,
        None => None,
    };
    let Some(user) = user else {
        return Ok(Err(SignInProblem::NotLinked));
    };
    let may_sign_in = call.api.sessions.may_sign_in(&user).await?;
    Ok(if may_sign_in { Ok(user) } else { Err(SignInProblem::Disabled) })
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
