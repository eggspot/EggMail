use bytes::Bytes;
use eggmail_core::BoxFuture;
use eggmail_core::https::{HttpsClient, HttpsError, HttpsMethod, HttpsRequest, HttpsResponse, ResponseBody};
use http::header::{CONTENT_TYPE, HeaderMap, HeaderName, HeaderValue};
use http::Method;
use url::Url;

use crate::client::{HttpClient, HttpRequest};
use crate::error::HttpError;
use crate::reach::Reach;

pub struct HttpsRequests {
    client: HttpClient,
    reach: Reach,
}

impl HttpsRequests {
    pub fn new(client: HttpClient, reach: Reach) -> Self {
        Self { client, reach }
    }

    async fn exchange(&self, request: HttpsRequest<'_>) -> Result<HttpsResponse, HttpError> {
        let url = Url::parse(&request.url.to_string()).map_err(|_| HttpError::UnsupportedUrl)?;
        let request_to_send = HttpRequest {
            method: match request.method {
                HttpsMethod::Get => Method::GET,
                HttpsMethod::Post => Method::POST,
            },
            url: &url,
            headers: headers_of(request.headers)?,
            body: Bytes::copy_from_slice(request.body),
            reach: self.reach.clone(),
        };
        let response = self.client.send(request_to_send).await?;
        let status = response.status.as_u16();
        let content_type = response.header(CONTENT_TYPE.as_str()).map(str::to_owned);
        let content = response.body.read(request.max_response_bytes).await?;
        let body =
            if content.is_complete { ResponseBody::Complete(content.bytes) } else { ResponseBody::TooLarge };
        Ok(HttpsResponse { status, content_type, body })
    }
}

impl HttpsClient for HttpsRequests {
    fn send<'a>(&'a self, request: HttpsRequest<'a>) -> BoxFuture<'a, Result<HttpsResponse, HttpsError>> {
        Box::pin(async move { self.exchange(request).await.map_err(|error| https_error(&error)) })
    }
}

fn headers_of(headers: &[(&str, &str)]) -> Result<HeaderMap, HttpError> {
    let mut map = HeaderMap::with_capacity(headers.len());
    for (name, value) in headers {
        let name = HeaderName::try_from(*name).map_err(|_| HttpError::InvalidRequest)?;
        map.append(name, HeaderValue::try_from(*value).map_err(|_| HttpError::InvalidRequest)?);
    }

    Ok(map)
}

fn https_error(error: &HttpError) -> HttpsError {
    match error {
        HttpError::AddressRefused => HttpsError::NonPublicAddress,
        _ if error.is_certificate_refused() => HttpsError::InvalidCertificate,
        _ if error.is_invalid_response() => HttpsError::InvalidResponse,
        _ => HttpsError::Connection,
    }
}
