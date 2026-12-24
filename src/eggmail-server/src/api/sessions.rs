use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_storage::records::{DashboardRole, DashboardSession, DashboardUser, DashboardUserChange, EndedSessions};
use eggmail_storage::stores::config::ConfigStore;
use http::{HeaderMap, HeaderValue, header};
use serde::{Deserialize, Serialize};

use super::BASE_PATH;
use super::answers::{self, Answer, optional_id};
use super::authentication::{Caller, Identity, Scope};
use super::call::{Call, ClientConnection};
use super::errors::{ApiError, ErrorCode, FieldErrors};
use super::text::{is_blank, is_longer_than};
use crate::security::api_keys::{digest_of, random_text};
use crate::security::auth_throttle::{AuthThrottle, user_key};
use crate::security::dashboard_accounts::{LONGEST_PASSWORD, LONGEST_USER_NAME, hash_of};
use crate::security::passwords::{self, HashingPlace};
use crate::settings::api::{ApiSettings, CookieSecurity};

pub const SESSION_COOKIE: &str = "eggmail_session";
const SECRET_BYTES: usize = 32;
const CSRF_TOKEN_BYTES: usize = 16;
pub const ATTEMPT_SECONDS: u32 = 10 * 60;
const PURGE_INTERVAL: Duration = Duration::from_mins(10);
const INVALID_LOGIN: &str = "Invalid user or password.";

pub struct Sessions {
    config: ConfigStore,
    clock: Arc<dyn Clock>,
    throttle: Arc<AuthThrottle>,
    lifetime: Duration,
    remembered_lifetime: Duration,
    cookie_security: CookieSecurity,
    last_purge: Mutex<Option<Duration>>,
}

#[derive(Debug, Clone, Copy)]
pub struct AttemptCookie {
    pub name: &'static str,
    pub path: &'static str,
}

pub(super) struct OpenedSession {
    secret: String,
    remembered_for: Option<Duration>,
}

struct SignIn {
    user: DashboardUser,
    session: OpenedSession,
}

impl Sessions {
    pub fn new(
        config: ConfigStore,
        clock: Arc<dyn Clock>,
        throttle: Arc<AuthThrottle>,
        settings: &ApiSettings,
    ) -> Self {
        Self {
            config,
            clock,
            throttle,
            lifetime: settings.session_lifetime,
            remembered_lifetime: settings.remembered_session_lifetime,
            cookie_security: settings.cookie_security,
            last_purge: Mutex::default(),
        }
    }

    async fn sign_in(
        &self,
        client: ClientConnection,
        previous_secret: Option<&str>,
        user_name: &str,
        password: String,
        wants_to_stay: bool,
    ) -> Result<SignIn, ApiError> {
        let user = self.checked_user(client, user_name, &password).await?;
        let Some(session) = self.open(&user, previous_secret, wants_to_stay).await? else {
            return Err(ApiError::unauthorized(INVALID_LOGIN));
        };
        self.renew_hash(&user, &password).await?;
        Ok(SignIn { user, session })
    }

    pub(super) async fn open(
        &self,
        user: &DashboardUser,
        previous_secret: Option<&str>,
        wants_to_stay: bool,
    ) -> Result<Option<OpenedSession>, ApiError> {
        if let Some(previous) = previous_secret {
            self.config.delete_dashboard_session(&digest_of(previous)).await?;
        }

        self.purge_expired().await?;
        let secret = random_text::<SECRET_BYTES>();
        let now = self.clock.now();
        let is_remembered = wants_to_stay && user.role != DashboardRole::Admin;
        let remembered_for = is_remembered.then_some(self.remembered_lifetime);
        let session = DashboardSession {
            id_hash: digest_of(&secret),
            user_id: user.id,
            csrf_token: random_text::<CSRF_TOKEN_BYTES>(),
            created_at: now,
            last_seen_at: now,
            expires_at: now + remembered_for.unwrap_or(self.lifetime),
            is_remembered,
            address: None,
            program: None,
            signed_in_by: "password".to_owned(),
        };
        let is_open = self.config.add_dashboard_session_of_verified_user(&session, user).await?;
        Ok(is_open.then_some(OpenedSession { secret, remembered_for }))
    }

    async fn checked_user(
        &self,
        client: ClientConnection,
        user_name: &str,
        password: &str,
    ) -> Result<DashboardUser, ApiError> {
        let (address, user_key) = (client.address.to_string(), user_key(user_name));
        let place = HashingPlace::take().await;
        let check = self.throttle.check(&[&address, &user_key]).await;
        if let Some(retry_after) = check.retry_after {
            return Err(ApiError::rate_limited("Too many failed sign-in attempts. Try again later.", retry_after));
        }

        let Some(user) = self.verified_user(&place, user_name, password).await? else {
            self.throttle.record_failure(&[&address, &user_key]).await;
            return Err(ApiError::unauthorized(INVALID_LOGIN));
        };
        self.throttle.record_success(&check, &[&user_key]).await;
        Ok(user)
    }

    async fn verified_user(
        &self,
        place: &HashingPlace,
        user_name: &str,
        password: &str,
    ) -> Result<Option<DashboardUser>, ApiError> {
        let user = self.config.find_dashboard_user(user_name).await?;
        let stored = user.as_ref().map(|user| user.password_hash.clone());
        let is_verified = place.verify(password.to_owned(), stored).await;
        match user.filter(|_| is_verified) {
            Some(user) if self.may_sign_in(&user).await? => Ok(Some(user)),
            _ => Ok(None),
        }
    }

    pub(super) async fn may_sign_in(&self, user: &DashboardUser) -> Result<bool, ApiError> {
        if !user.enabled || user.role == DashboardRole::Admin {
            return Ok(user.enabled);
        }

        let tenant = match user.tenant_id {
            Some(tenant_id) => self.config.tenant(tenant_id).await?,
            None => None,
        };
        Ok(tenant.is_some_and(|tenant| tenant.enabled))
    }

    async fn renew_hash(&self, user: &DashboardUser, password: &str) -> Result<(), ApiError> {
        let verified = &user.password_hash;
        if !passwords::needs_new_hash(verified) {
            return Ok(());
        }

        let renewed = hash_of(password).await?;
        let renewed =
            if passwords::requires_change(verified) { passwords::with_change_required(&renewed) } else { renewed };
        let change = DashboardUserChange {
            password_hash: Some(renewed),
            only_if_password_hash: Some(verified.clone()),
            ..DashboardUserChange::default()
        };
        self.config.update_dashboard_user(user.id, &change, &EndedSessions::None).await?;
        Ok(())
    }

    async fn purge_expired(&self) -> Result<(), ApiError> {
        if self.is_purge_due() {
            self.config.delete_expired_dashboard_sessions(self.clock.now()).await?;
        }

        Ok(())
    }

    fn is_purge_due(&self) -> bool {
        let now = self.clock.monotonic();
        let mut last = self.last_purge.lock().unwrap_or_else(PoisonError::into_inner);
        let is_due = last.is_none_or(|last| now.saturating_sub(last) >= PURGE_INTERVAL);
        if is_due {
            *last = Some(now);
        }

        is_due
    }

    pub(super) fn cookie_of(&self, client: ClientConnection, session: &OpenedSession) -> HeaderValue {
        let lifetime = session.remembered_for.map(|kept| format!("; Max-Age={}", kept.as_secs()));
        self.cookie(client, &session.secret, &lifetime.unwrap_or_default())
    }

    fn removed_cookie(&self, client: ClientConnection) -> HeaderValue {
        self.cookie(client, "", "; Max-Age=0; Expires=Thu, 01 Jan 1970 00:00:00 GMT")
    }

    pub(super) fn attempt_cookie(&self, client: ClientConnection, attempt: AttemptCookie, value: &str) -> HeaderValue {
        let (secure, seconds) = (self.secure_attribute(client), if value.is_empty() { 0 } else { ATTEMPT_SECONDS });
        let AttemptCookie { name, path } = attempt;
        let cookie =
            format!("{name}={value}; Path={BASE_PATH}{path}; HttpOnly; SameSite=Lax{secure}; Max-Age={seconds}");
        HeaderValue::try_from(cookie).expect("the cookie of a sign-in is plain ASCII")
    }

    fn secure_attribute(&self, client: ClientConnection) -> &'static str {
        let is_secure = match self.cookie_security {
            CookieSecurity::Always => true,
            CookieSecurity::Never => false,
            CookieSecurity::Auto => client.is_encrypted || !client.address.is_loopback(),
        };
        if is_secure { "; Secure" } else { "" }
    }

    fn cookie(&self, client: ClientConnection, secret: &str, lifetime: &str) -> HeaderValue {
        let secure = self.secure_attribute(client);
        let cookie = format!("{SESSION_COOKIE}={secret}; Path=/; HttpOnly; SameSite=Strict{secure}{lifetime}");
        HeaderValue::try_from(cookie).expect("a session cookie is plain ASCII")
    }
}

pub fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let pairs = headers.get_all(header::COOKIE).into_iter().filter_map(|value| value.to_str().ok());
    let mut pairs = pairs.flat_map(|line| line.split(';')).filter_map(|pair| pair.trim().split_once('='));
    pairs.find(|(existing, value)| *existing == name && !value.is_empty()).map(|(_, value)| value)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignInRequest {
    user: Option<String>,
    password: Option<String>,
    remember: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SessionAnswer {
    user: String,
    role: &'static str,
    tenant_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MeAnswer {
    user: String,
    user_id: Option<String>,
    role: &'static str,
    tenant_id: Option<String>,
    tenant_name: Option<String>,
    csrf_token: Option<String>,
    authenticated_by: &'static str,
    scopes: Option<Vec<&'static str>>,
    must_change_password: bool,
}

pub async fn sign_in(call: Call) -> Answer {
    let request: SignInRequest = call.read().await?;
    let is_usable = |text: &Option<String>, max: usize| text.as_ref().is_some_and(|text| !is_longer_than(text, max));
    let mut errors = FieldErrors::default();
    if is_blank(request.user.as_deref()) || !is_usable(&request.user, LONGEST_USER_NAME) {
        errors.add("user", "A user name is required.");
    }

    if request.password.as_ref().is_none_or(String::is_empty) || !is_usable(&request.password, LONGEST_PASSWORD) {
        errors.add("password", "A password is required.");
    }

    errors.check()?;
    let (user_name, password) = (request.user.unwrap_or_default(), request.password.unwrap_or_default());
    let sessions = &call.api.sessions;
    let previous = cookie_value(call.headers(), SESSION_COOKIE);
    let wants_to_stay = request.remember.unwrap_or(false);
    let SignIn { user, session } = sessions.sign_in(call.client, previous, &user_name, password, wants_to_stay).await?;
    let mut answer = answers::ok(&SessionAnswer {
        user: user.user_name,
        role: user.role.name(),
        tenant_id: optional_id(user.tenant_id),
    })?;
    answer.headers_mut().insert(header::SET_COOKIE, sessions.cookie_of(call.client, &session));
    Ok(answer)
}

pub async fn sign_out(call: Call) -> Answer {
    if let Some(id_hash) = ended_session(&call).await? {
        call.api.storage.config.delete_dashboard_session(&id_hash).await?;
    }

    let mut answer = answers::no_content()?;
    answer.headers_mut().insert(header::SET_COOKIE, call.api.sessions.removed_cookie(call.client));
    Ok(answer)
}

async fn ended_session(call: &Call) -> Result<Option<Vec<u8>>, ApiError> {
    let Some(cookie) = cookie_value(call.headers(), SESSION_COOKIE) else {
        return Ok(None);
    };
    if call.headers().get(header::AUTHORIZATION).is_some_and(|value| !value.is_empty()) {
        return Ok(None);
    }

    match call.authenticate().await {
        Ok(caller) => Ok(caller.session().map(|session| session.id_hash.clone())),
        Err(error) if error.code == ErrorCode::Unauthorized => Ok(None),
        Err(error) if error.code == ErrorCode::TenantDisabled => Ok(Some(digest_of(cookie))),
        Err(error) => Err(error),
    }
}

pub async fn me(call: Call) -> Answer {
    let Caller { name, role, home_tenant_id, home_tenant, identity } = call.authenticate().await?;
    let (authenticated_by, scopes, session) = match identity {
        Identity::Session(session) => ("session", None, Some(session)),
        Identity::ApiKey(scopes) => {
            let mut names: Vec<_> = scopes.into_iter().map(Scope::name).collect();
            names.sort_unstable();
            ("api_key", Some(names), None)
        }
        Identity::AdminKey(scopes) => {
            let mut names = scopes.names();
            names.sort_unstable();
            ("api_key", Some(names), None)
        }
    };
    answers::ok(&MeAnswer {
        user: name,
        user_id: optional_id(session.as_ref().map(|session| session.user_id)),
        role: role.map_or("admin_key", DashboardRole::name),
        tenant_id: optional_id(home_tenant_id),
        tenant_name: home_tenant.map(|tenant| tenant.name),
        must_change_password: session.as_ref().is_some_and(|session| session.must_change_password),
        csrf_token: session.map(|session| session.csrf_token),
        authenticated_by,
        scopes,
    })
}
