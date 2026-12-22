use axum::body::Body;
use axum::response::Response;
use eggmail_core::{ids, timestamps};
use http::{HeaderValue, StatusCode, header};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use super::errors::ApiError;

pub type Answer = Result<Response, ApiError>;

pub const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
const JSON: HeaderValue = HeaderValue::from_static("application/json; charset=utf-8");

#[derive(Serialize)]
pub struct Listing<T> {
    pub items: Vec<T>,
    pub next_cursor: Option<String>,
}

pub fn json(status: StatusCode, value: &impl Serialize) -> Response {
    let body = serde_json::to_vec(value).expect("answers hold only text, numbers, flags and plain JSON values");
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, JSON);
    response
}

pub fn ok(value: &impl Serialize) -> Answer {
    Ok(json(StatusCode::OK, value))
}

pub fn accepted(value: &impl Serialize) -> Answer {
    Ok(json(StatusCode::ACCEPTED, value))
}

pub fn created(location: &str, value: &impl Serialize) -> Answer {
    let mut response = json(StatusCode::CREATED, value);
    let location = HeaderValue::try_from(location).map_err(ApiError::failed)?;
    response.headers_mut().insert(header::LOCATION, location);
    Ok(response)
}

pub fn no_content() -> Answer {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = StatusCode::NO_CONTENT;
    Ok(response)
}

pub fn optional_id(id: Option<Uuid>) -> Option<String> {
    id.map(ids::compact)
}

pub fn optional_time(at: Option<OffsetDateTime>) -> Option<String> {
    at.map(timestamps::iso_milliseconds)
}
