use std::collections::HashSet;
use std::fmt;
use std::marker::PhantomData;

use aws_lc_rs::digest::{SHA256, digest};
use axum::body::Body;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use eggmail_core::hex;
use http::{HeaderMap, header};
use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use serde::de::{DeserializeOwned, Deserializer, Error as _, MapAccess, Visitor};
use serde::{Deserialize, de};
use uuid::Uuid;

use super::background::run_where_it_fits;
use super::errors::{ApiError, ErrorCode};
use super::query::parse_id;

const NOT_BASE64: &str = "Not valid base64.";
const BODY_REQUIRED: &str = "A JSON object body is required.";

pub struct Digested<T> {
    pub value: T,
    pub digest: String,
    pub size: usize,
}

pub async fn read<T: DeserializeOwned + Send + 'static>(
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
    look: impl FnOnce(&[u8]),
) -> Result<T, ApiError> {
    let bytes = read_body(headers, body, max_bytes).await?;
    look(&bytes);
    run_where_it_fits(bytes.len(), move || decode(&bytes)).await
}

pub async fn read_with_digest<T: DeserializeOwned + Send + 'static>(
    headers: &HeaderMap,
    body: Body,
    max_bytes: usize,
) -> Result<Digested<T>, ApiError> {
    let bytes = read_body(headers, body, max_bytes).await?;
    let size = bytes.len();
    let decode_and_digest = move || {
        let digest = format!("sha256:{}", hex::encode(digest(&SHA256, &bytes).as_ref()));
        Ok(Digested { value: decode(&bytes)?, digest, size })
    };
    run_where_it_fits(size, decode_and_digest).await
}

async fn read_body(headers: &HeaderMap, body: Body, max_bytes: usize) -> Result<Bytes, ApiError> {
    if declared_length(headers).is_some_and(|length| length > max_bytes as u64) {
        return Err(too_large(max_bytes));
    }

    if declared_length(headers) == Some(0) {
        return Err(ApiError::invalid("$", BODY_REQUIRED));
    }

    if !is_json(headers) {
        let detail = "The request body must be application/json.";
        return Err(ApiError::new(ErrorCode::UnsupportedMediaType, detail));
    }

    read_bytes(headers, body, max_bytes).await
}

pub async fn read_bytes(headers: &HeaderMap, body: Body, max_bytes: usize) -> Result<Bytes, ApiError> {
    if declared_length(headers).is_some_and(|length| length > max_bytes as u64) {
        return Err(too_large(max_bytes));
    }

    match Limited::new(body, max_bytes).collect().await {
        Ok(collected) => Ok(collected.to_bytes()),
        Err(error) if error.is::<LengthLimitError>() => Err(too_large(max_bytes)),
        Err(_) => Err(ApiError::invalid("$", "The request could not be read.")),
    }
}

pub fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers.get(header::CONTENT_LENGTH)?.to_str().ok()?.parse().ok()
}

fn is_json(headers: &HeaderMap) -> bool {
    let media_type = headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
    let media_type = media_type.and_then(|value| value.split(';').next()).unwrap_or_default().trim();
    let is_type = |suffix: &str| {
        let start = media_type.len().checked_sub(suffix.len());
        start.and_then(|start| media_type.get(start..)).is_some_and(|end| end.eq_ignore_ascii_case(suffix))
    };
    media_type.eq_ignore_ascii_case("application/json") || is_type("+json")
}

fn too_large(max_bytes: usize) -> ApiError {
    ApiError::too_large(format!("The request body is larger than the allowed {max_bytes} bytes."))
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, ApiError> {
    let first = bytes.iter().find(|byte| !byte.is_ascii_whitespace());
    let malformed = || ApiError::invalid("$", "Missing, malformed or of the wrong type.");
    match first {
        None => return Err(ApiError::invalid("$", BODY_REQUIRED)),
        Some(b'{' | b'n') => {}
        Some(_) => return Err(malformed()),
    }

    let mut json = serde_json::Deserializer::from_slice(bytes);
    let value: Option<T> = serde_path_to_error::deserialize(&mut json).map_err(|error| invalid_member(&error))?;
    json.end().map_err(|_| malformed())?;
    value.ok_or_else(|| ApiError::invalid("$", BODY_REQUIRED))
}

fn invalid_member(error: &serde_path_to_error::Error<serde_json::Error>) -> ApiError {
    let problem = error.inner().to_string();
    let message = if problem.starts_with("unknown field") {
        "Unknown member."
    } else if problem.starts_with(NOT_BASE64) {
        NOT_BASE64
    } else {
        "Missing, malformed or of the wrong type."
    };
    let path = error.path().to_string();
    ApiError::invalid(if path == "." || path == "?" { "$".to_owned() } else { path }, message)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base64Bytes(pub Vec<u8>);

impl<'de> Deserialize<'de> for Base64Bytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextVisitor;

        impl Visitor<'_> for TextVisitor {
            type Value = Base64Bytes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("base64 text")
            }

            fn visit_str<E: de::Error>(self, text: &str) -> Result<Base64Bytes, E> {
                STANDARD.decode(text).map(Base64Bytes).map_err(|_| E::custom(NOT_BASE64))
            }
        }

        deserializer.deserialize_str(TextVisitor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Id(pub Uuid);

impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_id(&text).map(Self).ok_or_else(|| D::Error::custom("not an id"))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Members<V>(pub Vec<(String, V)>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Members<V> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MembersVisitor<V>(PhantomData<V>);

        impl<'de, V: Deserialize<'de>> Visitor<'de> for MembersVisitor<V> {
            type Value = Members<V>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Members<V>, A::Error> {
                let (mut names, mut members) = (HashSet::new(), Vec::new());
                while let Some((name, value)) = map.next_entry::<String, V>()? {
                    if !names.insert(name.clone()) {
                        return Err(A::Error::custom("duplicate member"));
                    }

                    members.push((name, value));
                }

                Ok(Members(members))
            }
        }

        deserializer.deserialize_map(MembersVisitor(PhantomData))
    }
}

pub fn even_null<'de, T: Deserialize<'de>, D: Deserializer<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}
