use axum::body::Body;
use axum::response::Response;
use bytes::Bytes;
use http::{HeaderName, HeaderValue, header};

use super::answers::Answer;
use super::errors::ApiError;

pub const BINARY: &str = "application/octet-stream";
pub const EMAIL_MESSAGE: &str = "message/rfc822";
const MAX_MEDIA_TYPE_LENGTH: usize = 127;
const ORIGINAL_CONTENT_TYPE: HeaderName = HeaderName::from_static("x-original-content-type");
const NOTHING_MAY_RUN: HeaderValue = HeaderValue::from_static("default-src 'none'; sandbox");

pub struct Download {
    pub content: Bytes,
    pub content_type: &'static str,
    pub file_name: String,
    pub original_content_type: Option<String>,
}

impl Download {
    pub fn into_answer(self) -> Answer {
        let disposition = format!("attachment; filename=\"{}\"", self.file_name);
        let mut response = Response::new(Body::from(self.content));
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(self.content_type));
        headers.insert(header::CONTENT_DISPOSITION, HeaderValue::try_from(disposition).map_err(ApiError::failed)?);
        headers.insert(header::CONTENT_SECURITY_POLICY, NOTHING_MAY_RUN);
        if let Some(claimed) = self.original_content_type {
            let claimed = if is_media_type(&claimed) { claimed.as_str() } else { BINARY };
            headers.insert(ORIGINAL_CONTENT_TYPE, HeaderValue::try_from(claimed).map_err(ApiError::failed)?);
        }

        Ok(response)
    }
}

pub fn message_file(content: Bytes, name: &str) -> Answer {
    let file_name = format!("{name}.eml");
    Download { content, content_type: EMAIL_MESSAGE, file_name, original_content_type: None }.into_answer()
}

pub fn is_media_type(text: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'+' | b'-' | b'_');
    (1..=MAX_MEDIA_TYPE_LENGTH).contains(&text.len()) && text.bytes().all(is_allowed) && text.matches('/').count() == 1
}
