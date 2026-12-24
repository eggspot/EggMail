mod groups;
mod patch;
mod users;

use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use http::{HeaderValue, StatusCode, header};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::Api;
use super::audited::actor_of;
use super::authentication::TenantCaller;
use super::call::Call;
use super::errors::{ApiError, ErrorCode, FieldErrors};
use super::external_ids;
use crate::audit::{AuditEvent, AuditObject};

const CONTENT_TYPE: HeaderValue = HeaderValue::from_static("application/scim+json; charset=utf-8");
const ERROR: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
const LIST: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
pub const USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
pub const GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const CONFIG: &str = "urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig";
const RESOURCE_TYPE: &str = "urn:ietf:params:scim:schemas:core:2.0:ResourceType";
const DEFAULT_COUNT: usize = 100;
const MOST_COUNT: usize = 200;

pub type ScimAnswer = Result<Response, ScimError>;

#[derive(Debug)]
pub struct ScimError {
    status: StatusCode,
    kind: Option<&'static str>,
    detail: String,
}

impl ScimError {
    pub fn new(status: StatusCode, detail: impl Into<String>) -> Self {
        Self { status, kind: None, detail: detail.into() }
    }

    pub fn invalid(detail: impl Into<String>) -> Self {
        Self { kind: Some("invalidValue"), ..Self::new(StatusCode::BAD_REQUEST, detail) }
    }

    pub fn taken(detail: impl Into<String>) -> Self {
        Self { kind: Some("uniqueness"), ..Self::new(StatusCode::CONFLICT, detail) }
    }

    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "Not found.")
    }
}

impl From<ApiError> for ScimError {
    fn from(error: ApiError) -> Self {
        let fields: Vec<String> =
            error.fields.iter().map(|field| format!("{}: {}", field.field, field.message)).collect();
        let detail = if fields.is_empty() { error.detail.into_owned() } else { fields.join(" ") };
        let kind = match error.code {
            ErrorCode::ValidationFailed => Some("invalidValue"),
            ErrorCode::Conflict => Some("uniqueness"),
            _ => None,
        };
        Self { status: error.code.status(), kind, detail }
    }
}

impl From<eggmail_storage::StorageError> for ScimError {
    fn from(error: eggmail_storage::StorageError) -> Self {
        ApiError::from(error).into()
    }
}

impl From<crate::error::ServerError> for ScimError {
    fn from(error: crate::error::ServerError) -> Self {
        ApiError::from(error).into()
    }
}

impl IntoResponse for ScimError {
    fn into_response(self) -> Response {
        let mut body = json!({ "schemas": [ERROR], "status": self.status.as_u16().to_string(), "detail": self.detail });
        if let Some(kind) = self.kind {
            body["scimType"] = kind.into();
        }

        answer(self.status, &body)
    }
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/ServiceProviderConfig", get(describe))
        .route("/ResourceTypes", get(resource_types))
        .route("/Schemas", get(schemas))
        .route("/Users", get(users::list).post(users::create))
        .route("/Users/{id}", get(users::show).put(users::replace).patch(users::patch).delete(users::remove))
        .route("/Groups", get(groups::list).post(groups::create))
        .route("/Groups/{id}", get(groups::show).put(groups::replace).patch(groups::patch).delete(groups::remove))
        .fallback(any(unknown))
}

async fn unknown() -> ScimError {
    ScimError::not_found()
}

async fn describe() -> Response {
    let supported = |is_supported: bool| json!({ "supported": is_supported });
    answer(
        StatusCode::OK,
        &json!({
            "schemas": [CONFIG],
            "patch": supported(true),
            "bulk": { "supported": false, "maxOperations": 0, "maxPayloadSize": 0 },
            "filter": { "supported": true, "maxResults": MOST_COUNT },
            "changePassword": supported(false),
            "sort": supported(false),
            "etag": supported(false),
            "authenticationSchemes": [{
                "type": "oauthbearertoken",
                "name": "API key",
                "description": "An API key of the company with the scope 'people', as a bearer token",
                "primary": true,
            }],
        }),
    )
}

async fn resource_types() -> Response {
    let kind = |name: &str, endpoint: &str, schema: &str| json!({ "schemas": [RESOURCE_TYPE], "id": name, "name": name, "endpoint": endpoint, "schema": schema });
    list_of(vec![kind("User", "/Users", USER), kind("Group", "/Groups", GROUP)], 1, 2)
}

async fn schemas() -> Response {
    let text = |name: &str, is_required: bool| {
        json!({
            "name": name, "type": "string", "multiValued": false, "required": is_required,
            "mutability": "readWrite", "returned": "default",
        })
    };
    let user = json!({
        "id": USER, "name": "User",
        "attributes": [
            text("userName", true), text("displayName", false), text("externalId", false),
            { "name": "active", "type": "boolean", "multiValued": false, "required": false,
              "mutability": "readWrite", "returned": "default" },
        ],
    });
    let group = json!({
        "id": GROUP, "name": "Group",
        "attributes": [
            text("displayName", true), text("externalId", false),
            { "name": "members", "type": "complex", "multiValued": true, "required": false,
              "mutability": "readWrite", "returned": "default" },
        ],
    });
    list_of(vec![user, group], 1, 2)
}

pub fn answer(status: StatusCode, value: &impl Serialize) -> Response {
    let body = serde_json::to_vec(value).expect("answers hold only plain JSON values");
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, CONTENT_TYPE);
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

pub fn list_of(items: Vec<Value>, start: usize, total: usize) -> Response {
    let page = json!({
        "schemas": [LIST],
        "totalResults": total,
        "startIndex": start,
        "itemsPerPage": items.len(),
        "Resources": items,
    });
    answer(StatusCode::OK, &page)
}

pub fn checked_external_id(external_id: Option<String>) -> Result<Option<String>, ScimError> {
    let mut errors = FieldErrors::default();
    external_ids::check(external_id.as_deref(), &mut errors);
    errors.check()?;
    Ok(external_id)
}

pub struct Asked {
    pub filter: Option<(String, String)>,
    start: usize,
    count: usize,
}

impl Asked {
    pub fn of(call: &Call) -> Result<Self, ScimError> {
        let query = call.query();
        let number = |name: &str| query.value(name).and_then(|text| text.parse::<usize>().ok());
        let filter = match query.value("filter") {
            None => None,
            Some(filter) => {
                let parsed = parse_filter(filter);
                Some(parsed.ok_or_else(|| ScimError {
                    kind: Some("invalidFilter"),
                    ..ScimError::new(StatusCode::BAD_REQUEST, "Only 'attribute eq \"value\"' is supported.")
                })?)
            }
        };
        Ok(Self {
            filter,
            start: number("startIndex").unwrap_or(1).max(1),
            count: number("count").unwrap_or(DEFAULT_COUNT).min(MOST_COUNT),
        })
    }

    pub fn page(&self, items: Vec<Value>) -> Response {
        let total = items.len();
        let shown = items.into_iter().skip(self.start - 1).take(self.count).collect();
        list_of(shown, self.start, total)
    }
}

fn parse_filter(filter: &str) -> Option<(String, String)> {
    let (attribute, rest) = filter.trim().split_once(char::is_whitespace)?;
    let (operator, value) = rest.trim_start().split_once(char::is_whitespace)?;
    let value = value.trim().strip_prefix('"')?.strip_suffix('"')?;
    operator.eq_ignore_ascii_case("eq").then(|| (attribute.to_lowercase(), value.replace("\\\"", "\"")))
}

pub async fn note(call: &Call, caller: &TenantCaller, action: &str, kind: &'static str, key: String, name: &str) {
    let event = AuditEvent {
        tenant_id: Some(caller.tenant.id),
        actor: actor_of(&caller.caller, call.client.address),
        action: action.to_owned(),
        object: AuditObject { kind, key: Some(key), name: Some(name.to_owned()) },
        detail: Map::from_iter([("by".to_owned(), Value::from("scim"))]),
    };
    call.api.audit.record(event).await;
}

pub fn location(call: &Call, path: &str) -> String {
    let origin = call.api.company_providers.origin().unwrap_or_default();
    format!("{origin}/scim/v2/{path}")
}

#[cfg(test)]
mod tests;
