use std::sync::Arc;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};
use http::{HeaderValue, Method, StatusCode, header};

use super::{Api, BASE_PATH};

const OPEN_PATHS: [&str; 2] = ["/mail/", "/capabilities"];
const METHODS: HeaderValue = HeaderValue::from_static("GET, POST, PUT, PATCH, DELETE");
const REQUEST_HEADERS: HeaderValue = HeaderValue::from_static("authorization, content-type, idempotency-key");
const ANSWER_HEADERS: HeaderValue =
    HeaderValue::from_static("content-disposition, location, retry-after, x-original-content-type, x-request-id");
const REMEMBERED_SECONDS: HeaderValue = HeaderValue::from_static("7200");

pub async fn answer(State(api): State<Arc<Api>>, mut request: Request, next: Next) -> Response {
    let Some(origin) = origin_of_embedder(&api, &request) else {
        return next.run(request).await;
    };
    let is_question =
        request.method() == Method::OPTIONS && request.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut response = if is_question {
        let mut response = StatusCode::NO_CONTENT.into_response();
        let headers = response.headers_mut();
        headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, METHODS);
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, REQUEST_HEADERS);
        headers.insert(header::ACCESS_CONTROL_MAX_AGE, REMEMBERED_SECONDS);
        response
    } else {
        request.headers_mut().remove(header::COOKIE);
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, ANSWER_HEADERS);
    headers.append(header::VARY, HeaderValue::from_static("Origin"));
    response
}

fn origin_of_embedder(api: &Api, request: &Request) -> Option<HeaderValue> {
    let path = request.uri().path().strip_prefix(BASE_PATH)?;
    let origin = request.headers().get(header::ORIGIN)?;
    let is_open = OPEN_PATHS.iter().any(|open| path.starts_with(open));
    let is_known = api.limits().embed_origins.iter().any(|known| origin.as_bytes() == known.as_bytes());
    let is_own = api.settings().dashboard.public_origin().is_some_and(|own| origin.as_bytes() == own.as_bytes());
    (is_open && is_known && !is_own).then(|| origin.clone())
}
