use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::Hash;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aws_lc_rs::constant_time::verify_slices_are_equal;
use eggmail_core::IpNetwork;
use eggmail_core::clock::Clock;
use eggmail_storage::records::{
    AdminApiKey, AgentConnection, ApiKey, DashboardRole, DashboardSession, Tenant, UserAccessToken,
};
use eggmail_storage::stores::config::ConfigStore;
use http::request::Parts;
use http::{HeaderMap, Method, header};
use uuid::Uuid;

use super::audited::CallNotes;
use super::call::ClientConnection;
use super::errors::{ApiError, ErrorCode};
use super::query::parse_id;
use super::sessions::{SESSION_COOKIE, cookie_value};
use crate::company_policy::CompanyPolicy;
use crate::security::api_keys::{self, KeyKind};
use crate::security::passwords;
use crate::settings::Settings;

pub const CSRF_HEADER: &str = "x-csrf-token";
pub const TENANT_HEADER: &str = "x-tenant-id";
const TENANT_HEADER_AS_WRITTEN: &str = "X-Tenant-Id";
const TOUCH_INTERVAL: Duration = Duration::from_mins(1);
const MAX_REMEMBERED_TOUCHES: usize = 10_000;
pub const SIGNED_IN_ELSEWHERE: &str = "identity_provider";
const SESSION_ENDED: &str = "The session has ended. Sign in again.";
const INVALID_KEY: &str = "The API key is not valid.";
const INVALID_ACCESS_TOKEN: &str = "The access token is not valid or has expired.";
const INVALID_AGENT_KEY: &str = "The key of this AI connection is not valid, or the connection has ended.";
const AUTHENTICATION_REQUIRED: &str = "Authentication is required.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Scope {
    Send,
    Read,
    Domains,
    Webhooks,
    Suppressions,
    Keys,
    InboundRead,
    InboundWrite,
    Mailboxes,
    People,
    Protection,
    Compliance,
}

impl Scope {
    pub const ALL: [Self; 12] = [
        Self::Send,
        Self::Read,
        Self::Domains,
        Self::Webhooks,
        Self::Suppressions,
        Self::Keys,
        Self::InboundRead,
        Self::InboundWrite,
        Self::Mailboxes,
        Self::People,
        Self::Protection,
        Self::Compliance,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Send => "send",
            Self::Read => "read",
            Self::Domains => "domains",
            Self::Webhooks => "webhooks",
            Self::Suppressions => "suppressions",
            Self::Keys => "keys",
            Self::InboundRead => "inbound:read",
            Self::InboundWrite => "inbound:write",
            Self::Mailboxes => "mailboxes",
            Self::People => "people",
            Self::Protection => "protection",
            Self::Compliance => "compliance",
        }
    }

    pub fn of_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|scope| scope.name() == name)
    }

    pub fn of_stored(stored: &str) -> Vec<Self> {
        let named = |scope: &Self| stored.split([',', ' ']).any(|name| name == scope.name());
        Self::ALL.into_iter().filter(named).collect()
    }

    pub fn to_stored(scopes: &[Self]) -> String {
        let mut stored = String::new();
        for scope in Self::ALL.iter().filter(|scope| scopes.contains(scope)) {
            let separator = if stored.is_empty() { "" } else { "," };
            let _ = write!(stored, "{separator}{}", scope.name());
        }

        stored
    }

    pub fn all_names() -> String {
        Self::ALL.map(Self::name).join(", ")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AdminScope {
    Tenants,
    Users,
    Usage,
}

impl AdminScope {
    pub const ALL: [Self; 3] = [Self::Tenants, Self::Users, Self::Usage];

    pub fn name(self) -> &'static str {
        match self {
            Self::Tenants => "tenants",
            Self::Users => "users",
            Self::Usage => "usage",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdminKeyScopes {
    pub admin: Vec<AdminScope>,
    pub tenant: Vec<Scope>,
}

impl AdminKeyScopes {
    pub fn of_names(names: &[impl AsRef<str>]) -> Option<Self> {
        let has = |name: &str| names.iter().any(|existing| existing.as_ref() == name);
        let scopes = Self {
            admin: AdminScope::ALL.into_iter().filter(|scope| has(scope.name())).collect(),
            tenant: Scope::ALL.into_iter().filter(|scope| has(scope.name())).collect(),
        };
        let known = scopes.names();
        names.iter().all(|name| known.contains(&name.as_ref())).then_some(scopes)
    }

    pub fn of_stored(stored: &str) -> Self {
        let is_stored = |name: &&str| stored.split(',').any(|other| other == *name);
        let names: Vec<_> = Self::all_names().into_iter().filter(is_stored).collect();
        Self::of_names(&names).unwrap_or_default()
    }

    pub fn to_stored(&self) -> String {
        self.names().join(",")
    }

    pub fn names(&self) -> Vec<&'static str> {
        let admin = self.admin.iter().map(|scope| scope.name());
        admin.chain(self.tenant.iter().map(|scope| scope.name())).collect()
    }

    pub fn all_names() -> Vec<&'static str> {
        Self { admin: AdminScope::ALL.to_vec(), tenant: Scope::ALL.to_vec() }.names()
    }
}

#[derive(Debug, Clone)]
pub struct Caller {
    pub id: Option<Uuid>,
    pub name: String,
    pub role: Option<DashboardRole>,
    pub home_tenant_id: Option<Uuid>,
    pub home_tenant: Option<Tenant>,
    pub identity: Identity,
}

#[derive(Debug, Clone)]
pub enum Identity {
    ApiKey(Vec<Scope>),
    AdminKey(AdminKeyScopes),
    Session(SessionIdentity),
}

#[derive(Debug, Clone)]
pub struct SessionIdentity {
    pub user_id: Uuid,
    pub id_hash: Vec<u8>,
    pub csrf_token: String,
    pub must_change_password: bool,
    pub must_set_up_second_factor: bool,
    pub has_password: bool,
    pub scopes: Option<Vec<Scope>>,
}

#[derive(Debug, Clone)]
pub struct TenantCaller {
    pub caller: Caller,
    pub tenant: Tenant,
}

impl TenantCaller {
    pub fn refuse_the_operator(&self) -> Result<(), ApiError> {
        if self.caller.serves_every_tenant() {
            let detail = "Only administrators of the company read its mail; the operator of the server cannot.";
            return Err(ApiError::forbidden(detail).reason("company_only"));
        }

        Ok(())
    }

    pub fn require_every_scope(&self) -> Result<(), ApiError> {
        if self.caller.has_every_scope() {
            return Ok(());
        }

        let detail = "Only an administrator with every right decides which service signs people in.";
        Err(ApiError::forbidden(detail).reason("more_rights"))
    }
}

#[derive(Debug, Clone)]
pub struct Person {
    pub user_id: Uuid,
    pub user_name: String,
    pub tenant: Tenant,
    pub uses_access_token: bool,
}

impl Person {
    fn of(caller: Caller) -> Result<Self, ApiError> {
        let user_id = caller.session().map(|session| session.user_id);
        match (user_id, caller.home_tenant) {
            (Some(user_id), Some(tenant)) => {
                Ok(Self { user_id, user_name: caller.name, tenant, uses_access_token: false })
            }
            (Some(_), None) => {
                Err(ApiError::forbidden("An administrator has no mail here. Sign in as a user of a tenant."))
            }
            (None, _) => Err(ApiError::forbidden(
                "Mail belongs to people: sign in, or use an access token of a user (POST \
                 /admin/users/{id}/access-tokens). An API key does not open it.",
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentCaller {
    pub connection: AgentConnection,
    pub person: Person,
}

impl Caller {
    pub fn is_admin(&self) -> bool {
        self.role == Some(DashboardRole::Admin)
    }

    pub fn serves_every_tenant(&self) -> bool {
        self.is_admin() || matches!(self.identity, Identity::AdminKey(_))
    }

    pub fn has_admin_scope(&self, scope: AdminScope) -> bool {
        match &self.identity {
            Identity::AdminKey(scopes) => scopes.admin.contains(&scope),
            Identity::ApiKey(_) | Identity::Session(_) => self.is_admin(),
        }
    }

    pub fn has_scope(&self, scope: Scope) -> bool {
        match &self.identity {
            Identity::ApiKey(scopes) => scopes.contains(&scope),
            Identity::AdminKey(scopes) => scopes.tenant.contains(&scope),
            Identity::Session(session) => session.scopes.as_ref().is_none_or(|scopes| scopes.contains(&scope)),
        }
    }

    pub fn has_every_scope(&self) -> bool {
        Scope::ALL.into_iter().all(|scope| self.has_scope(scope))
    }

    pub fn require(&self, scope: Scope) -> Result<(), ApiError> {
        self.require_one_of(&[scope])
    }

    pub fn require_one_of(&self, scopes: &[Scope]) -> Result<(), ApiError> {
        if scopes.iter().any(|scope| self.has_scope(*scope)) {
            return Ok(());
        }

        let named = scopes.first().map_or("", |scope| scope.name());
        if self.session().is_some() {
            let detail = format!("Your account may not do this: it lacks '{named}'. Ask an administrator.");
            return Err(ApiError::forbidden(detail).reason("scope_missing"));
        }

        Err(ApiError::forbidden(format!("This API key lacks the '{named}' scope.")))
    }

    pub fn label(&self) -> String {
        match &self.identity {
            Identity::Session(_) => self.name.clone(),
            Identity::ApiKey(_) => format!("API key {}", self.name),
            Identity::AdminKey(_) => format!("admin key {}", self.name),
        }
    }

    pub fn session(&self) -> Option<&SessionIdentity> {
        match &self.identity {
            Identity::Session(session) => Some(session),
            Identity::ApiKey(_) | Identity::AdminKey(_) => None,
        }
    }
}

pub struct Authenticator {
    config: ConfigStore,
    clock: Arc<dyn Clock>,
    session_idle_timeout: Duration,
    admin_key_networks: Vec<IpNetwork>,
    has_admin_key_port: bool,
    administrators_need_second_factor: bool,
    mcp_url: Option<String>,
    touched_keys: TouchLog<Uuid>,
    touched_sessions: TouchLog<Vec<u8>>,
}

impl Authenticator {
    pub fn new(config: ConfigStore, clock: Arc<dyn Clock>, settings: &Settings) -> Self {
        Self {
            config,
            clock,
            session_idle_timeout: settings.api.session_idle_timeout,
            admin_key_networks: settings.api.admin_key_networks.clone(),
            has_admin_key_port: settings.api.admin_key_port.is_some(),
            administrators_need_second_factor: settings.api.administrators_need_second_factor,
            mcp_url: settings.mcp_url(),
            touched_keys: TouchLog::default(),
            touched_sessions: TouchLog::default(),
        }
    }

    pub async fn authenticate(&self, parts: &Parts, client: ClientConnection) -> Result<Caller, ApiError> {
        let caller = self.caller_of(parts, client).await?;
        if let Some(notes) = CallNotes::of(parts) {
            notes.note_caller(&caller, client.address);
        }

        Ok(caller)
    }

    async fn caller_of(&self, parts: &Parts, client: ClientConnection) -> Result<Caller, ApiError> {
        if let Some(authorization) = parts.headers.get(header::AUTHORIZATION).filter(|value| !value.is_empty()) {
            let token = bearer_token(authorization.to_str().unwrap_or_default())?;
            return match KeyKind::of_token(token) {
                Some(KeyKind::Tenant) => self.key_caller(token).await,
                Some(KeyKind::Admin) => {
                    self.check_place_of_admin_key(client, &parts.headers)?;
                    self.admin_key_caller(token).await
                }
                Some(KeyKind::Person) => {
                    self.person_with_token(token).await?;
                    Err(ApiError::forbidden("An access token of a user opens only the mail endpoints (/mail/...)."))
                }
                Some(KeyKind::Agent | KeyKind::AgentAccess | KeyKind::AgentRefresh) => {
                    Err(ApiError::forbidden("The key of an AI connection opens only /mcp."))
                }
                Some(KeyKind::LinkedServer) => {
                    Err(ApiError::forbidden("The secret of a linked server opens only the gateway endpoints."))
                }
                None => Err(ApiError::unauthorized(INVALID_KEY)),
            };
        }

        let cookie = cookie_value(&parts.headers, SESSION_COOKIE);
        let cookie = cookie.ok_or_else(|| ApiError::unauthorized(AUTHENTICATION_REQUIRED))?;
        let (caller, session) = self.session_caller(parts, cookie).await?;
        self.touch_session(&session).await;
        Ok(caller)
    }

    pub async fn person(&self, parts: &Parts, client: ClientConnection) -> Result<Person, ApiError> {
        match access_token_in(&parts.headers) {
            Some(token) => {
                let person = self.person_with_token(token).await?;
                if let Some(notes) = CallNotes::of(parts) {
                    notes.note_person(&person, client.address);
                }

                Ok(person)
            }
            None => Person::of(self.authenticate(parts, client).await?),
        }
    }

    pub async fn person_still_there(&self, parts: &Parts) -> Result<Person, ApiError> {
        if let Some(token) = access_token_in(&parts.headers) {
            return self.person_with_token(token).await;
        }

        let cookie = cookie_value(&parts.headers, SESSION_COOKIE);
        let cookie = cookie.ok_or_else(|| ApiError::unauthorized(AUTHENTICATION_REQUIRED))?;
        let (caller, _) = self.session_caller(parts, cookie).await?;
        Person::of(caller)
    }

    pub async fn agent(&self, headers: &HeaderMap) -> Result<AgentCaller, ApiError> {
        let authorization = headers.get(header::AUTHORIZATION).filter(|value| !value.is_empty());
        let authorization = authorization.ok_or_else(|| ApiError::unauthorized(AUTHENTICATION_REQUIRED))?;
        let token = bearer_token(authorization.to_str().unwrap_or_default())?;
        let digest = api_keys::digest_of(token);
        let connection = match KeyKind::of_token(token) {
            Some(KeyKind::Agent) => self.config.find_agent_connection_by_key(&digest).await?,
            Some(KeyKind::AgentAccess) => self.connection_of_access_token(&digest).await?,
            _ => None,
        };
        let connection = connection.ok_or_else(|| ApiError::unauthorized(INVALID_AGENT_KEY))?;
        let caller = self.agent_of(connection).await?;
        let id = caller.connection.id;
        if self.touched_keys.is_due(&id, self.clock.monotonic())
            && self.config.touch_agent_connection(id, self.clock.now()).await.is_err()
        {
            self.touched_keys.forget(&id);
        }

        Ok(caller)
    }

    pub async fn agent_still_there(&self, connection_id: Uuid) -> Result<AgentCaller, ApiError> {
        let connection = self.config.agent_connection(connection_id).await?;
        self.agent_of(connection.ok_or_else(|| ApiError::unauthorized(INVALID_AGENT_KEY))?).await
    }

    pub async fn agent_of(&self, connection: AgentConnection) -> Result<AgentCaller, ApiError> {
        let refused = || ApiError::unauthorized(INVALID_AGENT_KEY);
        if connection.revoked_at.is_some() {
            return Err(refused());
        }

        let user = self.config.dashboard_user(connection.user_id).await?;
        let user = user.filter(|user| user.enabled && user.role != DashboardRole::Admin).ok_or_else(refused)?;
        let tenant = self.enabled_tenant(user.tenant_id).await?;
        let person = Person { user_id: user.id, user_name: user.user_name, tenant, uses_access_token: true };
        Ok(AgentCaller { connection, person })
    }

    async fn connection_of_access_token(&self, digest: &[u8]) -> Result<Option<AgentConnection>, ApiError> {
        let now = self.clock.now();
        let opens_mcp = |token: &UserAccessToken| {
            verify_slices_are_equal(&token.token_hash, digest).is_ok()
                && token.expires_at > now
                && token.audience.is_some()
                && token.audience == self.mcp_url
        };
        let token = self.config.find_access_token(digest).await?.filter(opens_mcp);
        match token.and_then(|token| token.agent_connection_id) {
            Some(connection_id) => Ok(self.config.agent_connection(connection_id).await?),
            None => Ok(None),
        }
    }

    pub async fn with_tenant(&self, caller: Caller, headers: &HeaderMap) -> Result<TenantCaller, ApiError> {
        let asked = headers.get(TENANT_HEADER).map(|value| value.to_str().unwrap_or("?").trim());
        let asked = asked.filter(|asked| !asked.is_empty());
        if caller.serves_every_tenant() {
            let missing = "Admins must send the X-Tenant-Id header for tenant endpoints.";
            let asked = asked.ok_or_else(|| ApiError::invalid(TENANT_HEADER_AS_WRITTEN, missing))?;
            let tenant_id =
                parse_id(asked).ok_or_else(|| ApiError::invalid(TENANT_HEADER_AS_WRITTEN, "Not a valid tenant id."))?;
            let tenant = self.config.tenant(tenant_id).await?;
            let tenant = tenant.ok_or_else(|| ApiError::not_found("Unknown tenant."))?;
            return Ok(TenantCaller { caller, tenant });
        }

        if asked.is_some_and(|asked| parse_id(asked).is_none_or(|id| caller.home_tenant_id != Some(id))) {
            return Err(ApiError::forbidden("The X-Tenant-Id header does not match your tenant."));
        }

        match &caller.home_tenant {
            Some(tenant) if caller.role == Some(DashboardRole::Tenant) => {
                let tenant = tenant.clone();
                Ok(TenantCaller { caller, tenant })
            }
            _ => Err(ApiError::forbidden("This endpoint is for the administrators of a tenant.")),
        }
    }

    fn check_place_of_admin_key(&self, client: ClientConnection, headers: &HeaderMap) -> Result<(), ApiError> {
        let is_on_right_port = !self.has_admin_key_port || client.is_on_admin_key_port;
        if is_on_right_port && client.is_direct_from(&self.admin_key_networks, headers) {
            return Ok(());
        }

        Err(ApiError::forbidden("Admin keys are not accepted from here."))
    }

    async fn admin_key_caller(&self, token: &str) -> Result<Caller, ApiError> {
        let digest = api_keys::digest_of(token);
        let key = self.config.find_admin_api_key(&digest).await?;
        let is_live =
            |key: &AdminApiKey| key.revoked_at.is_none() && verify_slices_are_equal(&key.key_hash, &digest).is_ok();
        let key = key.filter(is_live).ok_or_else(|| ApiError::unauthorized(INVALID_KEY))?;
        if self.touched_keys.is_due(&key.id, self.clock.monotonic())
            && self.config.touch_admin_api_key(key.id, self.clock.now()).await.is_err()
        {
            self.touched_keys.forget(&key.id);
        }

        Ok(Caller {
            id: Some(key.id),
            name: key.name,
            role: None,
            home_tenant_id: None,
            home_tenant: None,
            identity: Identity::AdminKey(AdminKeyScopes::of_stored(&key.scopes)),
        })
    }

    async fn key_caller(&self, token: &str) -> Result<Caller, ApiError> {
        let digest = api_keys::digest_of(token);
        let key = self.config.find_api_key(&digest).await?;
        let is_live =
            |key: &ApiKey| key.revoked_at.is_none() && verify_slices_are_equal(&key.key_hash, &digest).is_ok();
        let key = key.filter(is_live).ok_or_else(|| ApiError::unauthorized(INVALID_KEY))?;
        let tenant = self.enabled_tenant(Some(key.tenant_id)).await?;
        if self.touched_keys.is_due(&key.id, self.clock.monotonic())
            && self.config.touch_api_key(key.id, self.clock.now()).await.is_err()
        {
            self.touched_keys.forget(&key.id);
        }

        Ok(Caller {
            id: Some(key.id),
            name: key.name,
            role: Some(DashboardRole::Tenant),
            home_tenant_id: Some(tenant.id),
            home_tenant: Some(tenant),
            identity: Identity::ApiKey(Scope::of_stored(&key.scopes)),
        })
    }

    async fn person_with_token(&self, token: &str) -> Result<Person, ApiError> {
        let digest = api_keys::digest_of(token);
        let refused = || ApiError::unauthorized(INVALID_ACCESS_TOKEN);
        let now = self.clock.now();
        let opens_mail = |token: &UserAccessToken| {
            verify_slices_are_equal(&token.token_hash, &digest).is_ok()
                && token.expires_at > now
                && token.agent_connection_id.is_none()
                && token.audience.is_none()
        };
        let token = self.config.find_access_token(&digest).await?.filter(opens_mail).ok_or_else(refused)?;
        let user = self.config.dashboard_user(token.user_id).await?;
        let user = user.filter(|user| user.enabled && user.role != DashboardRole::Admin).ok_or_else(refused)?;
        let tenant = self.enabled_tenant(user.tenant_id).await?;
        Ok(Person { user_id: user.id, user_name: user.user_name, tenant, uses_access_token: true })
    }

    async fn session_caller(&self, parts: &Parts, cookie: &str) -> Result<(Caller, DashboardSession), ApiError> {
        let id_hash = api_keys::digest_of(cookie);
        let ended = || ApiError::unauthorized(SESSION_ENDED);
        let session = self.config.find_dashboard_session(&id_hash).await?.ok_or_else(ended)?;
        let user = if self.is_live(&session, &id_hash) {
            self.config.dashboard_user(session.user_id).await?.filter(|user| user.enabled)
        } else {
            None
        };
        let Some(user) = user else {
            self.config.delete_dashboard_session(&id_hash).await?;
            return Err(ended());
        };
        if !matches!(parts.method, Method::GET | Method::HEAD | Method::OPTIONS)
            && !carries_token(&parts.headers, &session.csrf_token)
        {
            return Err(ApiError::forbidden("Missing or invalid X-CSRF-Token header."));
        }

        let home_tenant = match user.role {
            DashboardRole::Admin => None,
            DashboardRole::Tenant | DashboardRole::Member => Some(self.enabled_tenant(user.tenant_id).await?),
        };
        let has_password = session.signed_in_by != SIGNED_IN_ELSEWHERE;
        let must_change_password = has_password && passwords::requires_change(&user.password_hash);
        if must_change_password && !is_open_to_temporary_passwords(parts) {
            return Err(ApiError::new(
                ErrorCode::PasswordChangeRequired,
                "This account has a temporary password. Change it first (POST /me/password); until then only GET /me, \
                 POST /me/password and DELETE /session are allowed.",
            ));
        }

        let policy = home_tenant.as_ref().map(CompanyPolicy::of).unwrap_or_default();
        let is_required = match user.role {
            DashboardRole::Admin => self.administrators_need_second_factor,
            DashboardRole::Tenant | DashboardRole::Member => policy.requires_second_factor,
        };
        let must_set_up_second_factor = is_required && has_password && !user.has_second_factor;
        if must_set_up_second_factor && !is_open_before_second_factor(parts) {
            return Err(ApiError::new(
                ErrorCode::SecondFactorRequired,
                "Your company asks for a second step at sign-in. Set it up first (/me/second-factors); until then only \
                 the pages of your own account are open.",
            ));
        }

        let scopes = user.scopes.as_deref().filter(|_| user.role == DashboardRole::Tenant).map(Scope::of_stored);
        let identity = Identity::Session(SessionIdentity {
            user_id: user.id,
            id_hash,
            csrf_token: session.csrf_token.clone(),
            must_change_password,
            must_set_up_second_factor,
            has_password,
            scopes,
        });
        let caller = Caller {
            id: Some(user.id),
            name: user.user_name,
            role: Some(user.role),
            home_tenant_id: user.tenant_id,
            home_tenant,
            identity,
        };
        Ok((caller, session))
    }

    fn is_live(&self, session: &DashboardSession, id_hash: &[u8]) -> bool {
        let now = self.clock.now();
        verify_slices_are_equal(&session.id_hash, id_hash).is_ok()
            && session.expires_at > now
            && (session.is_remembered || now - session.last_seen_at <= self.session_idle_timeout)
    }

    async fn touch_session(&self, session: &DashboardSession) {
        let now = self.clock.now();
        if now - session.last_seen_at >= TOUCH_INTERVAL
            && self.touched_sessions.is_due(&session.id_hash, self.clock.monotonic())
            && self.config.touch_dashboard_session(&session.id_hash, now).await.is_err()
        {
            self.touched_sessions.forget(&session.id_hash);
        }
    }

    async fn enabled_tenant(&self, tenant_id: Option<Uuid>) -> Result<Tenant, ApiError> {
        let tenant = match tenant_id {
            Some(tenant_id) => self.config.tenant(tenant_id).await?,
            None => None,
        };
        let tenant = tenant.ok_or_else(|| ApiError::unauthorized("The account no longer exists."))?;
        if tenant.enabled {
            Ok(tenant)
        } else {
            Err(ApiError::new(ErrorCode::TenantDisabled, "This account is suspended."))
        }
    }
}

pub(super) fn bearer_token(authorization: &str) -> Result<&str, ApiError> {
    let (scheme, token) = authorization.split_once(' ').unwrap_or_default();
    if scheme.eq_ignore_ascii_case("Bearer") {
        Ok(token.trim())
    } else {
        Err(ApiError::unauthorized("Use the Authorization: Bearer <api key> header."))
    }
}

fn access_token_in(headers: &HeaderMap) -> Option<&str> {
    let token = bearer_token(headers.get(header::AUTHORIZATION)?.to_str().ok()?).ok()?;
    (KeyKind::of_token(token) == Some(KeyKind::Person)).then_some(token)
}

fn is_open_to_temporary_passwords(parts: &Parts) -> bool {
    let is_call = |method: Method, path: &str| parts.method == method && parts.uri.path() == path;
    is_call(Method::GET, "/me") || is_call(Method::POST, "/me/password") || is_call(Method::DELETE, "/session")
}

fn is_open_before_second_factor(parts: &Parts) -> bool {
    let path = parts.uri.path();
    is_open_to_temporary_passwords(parts) || path.starts_with("/me/second-factors") || path == "/me/recovery-codes"
}

fn carries_token(headers: &HeaderMap, expected: &str) -> bool {
    let supplied = headers.get(CSRF_HEADER).map(|value| value.as_bytes()).unwrap_or_default();
    !supplied.is_empty() && verify_slices_are_equal(supplied, expected.as_bytes()).is_ok()
}

struct TouchLog<K>(Mutex<HashMap<K, Duration>>);

impl<K> Default for TouchLog<K> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Clone + Eq + Hash> TouchLog<K> {
    fn is_due(&self, key: &K, now: Duration) -> bool {
        let mut touched = self.lock();
        if touched.get(key).is_some_and(|last| now.saturating_sub(*last) < TOUCH_INTERVAL) {
            return false;
        }

        if touched.len() >= MAX_REMEMBERED_TOUCHES {
            touched.clear();
        }

        touched.insert(key.clone(), now);
        true
    }

    fn forget(&self, key: &K) {
        self.lock().remove(key);
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<K, Duration>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
