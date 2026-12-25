use std::mem;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

use axum::body::Body;
use axum::extract::{FromRequest, FromRequestParts as _, RawPathParams, Request};
use bytes::Bytes;
use eggmail_core::IpNetwork;
use http::request::Parts;
use http::{HeaderMap, HeaderName, header};
use serde::de::DeserializeOwned;
use uuid::Uuid;

use super::Api;
use super::audited::CallNotes;
use super::authentication::{AdminScope, Caller, Person, Scope, TenantCaller};
use super::errors::ApiError;
use super::json::{self, Digested};
use super::query::{QueryReader, parse_id};
use crate::error::ServerError;

const FORWARDING_HEADERS: [HeaderName; 2] = [HeaderName::from_static("x-forwarded-for"), header::FORWARDED];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientConnection {
    pub address: IpAddr,
    pub is_encrypted: bool,
    pub is_on_admin_key_port: bool,
}

impl ClientConnection {
    pub fn is_direct_from(&self, networks: &[IpNetwork], headers: &HeaderMap) -> bool {
        let is_forwarded = FORWARDING_HEADERS.iter().any(|name| headers.contains_key(name));
        !is_forwarded && networks.iter().any(|network| network.contains(self.address))
    }
}

pub struct Call {
    pub api: Arc<Api>,
    pub client: ClientConnection,
    pub parts: Parts,
    path_values: Vec<(String, String)>,
    body: Mutex<Body>,
}

impl FromRequest<Arc<Api>> for Call {
    type Rejection = ApiError;

    async fn from_request(request: Request, api: &Arc<Api>) -> Result<Self, ApiError> {
        let (mut parts, body) = request.into_parts();
        let client = parts.extensions.get::<ClientConnection>().copied();
        let client =
            client.ok_or_else(|| ApiError::failed(ServerError::new("the request names no client connection")))?;
        let path_values = RawPathParams::from_request_parts(&mut parts, api).await.map_or_else(
            |_| Vec::new(),
            |values| values.iter().map(|(name, value)| (name.to_owned(), value.to_owned())).collect(),
        );
        Ok(Self { api: Arc::clone(api), client, parts, path_values, body: Mutex::new(body) })
    }
}

impl Call {
    pub fn headers(&self) -> &HeaderMap {
        &self.parts.headers
    }

    pub fn notes(&self) -> Option<&CallNotes> {
        CallNotes::of(&self.parts)
    }

    pub fn note_object(&self, name: &str) {
        if let Some(notes) = self.notes() {
            notes.note_object(name);
        }
    }

    pub fn note_detail(&self, name: &str, value: impl Into<serde_json::Value>) {
        if let Some(notes) = self.notes() {
            notes.note_detail(name, value);
        }
    }

    pub fn path_value(&self, name: &str) -> &str {
        let value = self.path_values.iter().find(|(existing, _)| existing == name);
        value.map_or("", |(_, value)| value)
    }

    pub fn path_id(&self, name: &str) -> Option<Uuid> {
        parse_id(self.path_value(name))
    }

    pub fn query(&self) -> QueryReader<'_> {
        QueryReader::of(&self.parts.uri)
    }

    pub async fn authenticate(&self) -> Result<Caller, ApiError> {
        self.api.authenticator.authenticate(&self.parts, self.client).await
    }

    pub async fn admin(&self) -> Result<Caller, ApiError> {
        let caller = self.authenticate().await?;
        if caller.is_admin() { Ok(caller) } else { Err(ApiError::forbidden("This endpoint requires the admin role.")) }
    }

    pub async fn admin_with(&self, scope: AdminScope) -> Result<Caller, ApiError> {
        let caller = self.authenticate().await?;
        if caller.has_admin_scope(scope) {
            return Ok(caller);
        }

        let detail =
            format!("This endpoint requires the admin role or an admin key with the '{}' scope.", scope.name());
        Err(ApiError::forbidden(detail))
    }

    pub async fn person(&self) -> Result<Person, ApiError> {
        self.api.authenticator.person(&self.parts, self.client).await
    }

    pub async fn person_signed_in(&self) -> Result<Person, ApiError> {
        let person = self.person().await?;
        if person.uses_access_token {
            let detail = "An access token is short-lived and cannot give lasting access. Sign in, or let the \
                          platform use POST /admin/users/{id}/app-passwords.";
            return Err(ApiError::forbidden(detail).reason("sign_in_required"));
        }

        Ok(person)
    }

    pub async fn tenant(&self, scope: Scope) -> Result<TenantCaller, ApiError> {
        let caller = self.authenticate().await?;
        caller.require(scope)?;
        self.in_tenant(caller).await
    }

    pub async fn tenant_with_one_of(&self, scopes: &[Scope]) -> Result<TenantCaller, ApiError> {
        let caller = self.authenticate().await?;
        caller.require_one_of(scopes)?;
        self.in_tenant(caller).await
    }

    async fn in_tenant(&self, caller: Caller) -> Result<TenantCaller, ApiError> {
        let caller = self.api.authenticator.with_tenant(caller, &self.parts.headers).await?;
        if let Some(notes) = self.notes() {
            notes.note_tenant(caller.tenant.id);
        }

        Ok(caller)
    }

    pub async fn tenant_with_any_scope(&self) -> Result<TenantCaller, ApiError> {
        let caller = self.authenticate().await?;
        self.in_tenant(caller).await
    }

    pub fn has_body(&self) -> bool {
        match self.headers().get(header::CONTENT_LENGTH) {
            Some(length) => length != "0",
            None => self.headers().contains_key(header::CONTENT_TYPE),
        }
    }

    pub async fn read<T: DeserializeOwned + Send + 'static>(&self) -> Result<T, ApiError> {
        let note_fields = |body: &[u8]| {
            if let Some(notes) = self.notes() {
                notes.note_fields(body);
            }
        };
        json::read(self.headers(), self.take_body(), self.api.limits().max_body_size, note_fields).await
    }

    pub async fn read_message<T: DeserializeOwned + Send + 'static>(&self) -> Result<Digested<T>, ApiError> {
        json::read_with_digest(self.headers(), self.take_body(), self.api.limits().max_send_body_size).await
    }

    pub async fn read_bytes(&self, max_bytes: usize) -> Result<Bytes, ApiError> {
        json::read_bytes(self.headers(), self.take_body(), max_bytes).await
    }

    fn take_body(&self) -> Body {
        mem::take(&mut *self.body.lock().unwrap_or_else(PoisonError::into_inner))
    }
}
