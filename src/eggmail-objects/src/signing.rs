use std::fmt::Write as _;

use aws_lc_rs::{digest, hmac};
use eggmail_core::hex;
use eggmail_http_client::{HeaderMap, HeaderName, HeaderValue, Method, Url, header};
use time::OffsetDateTime;
use time::macros::format_description;
use url::Position;
use zeroize::Zeroizing;

const ALGORITHM: &str = "AWS4-HMAC-SHA256";
const SERVICE: &str = "s3";
const SCOPE_END: &str = "aws4_request";
const DATE: HeaderName = HeaderName::from_static("x-amz-date");
const CONTENT_HASH: HeaderName = HeaderName::from_static("x-amz-content-sha256");

#[derive(Clone)]
pub struct Credentials {
    pub access_key_id: String,
    pub secret_access_key: Zeroizing<String>,
}

#[derive(Clone)]
pub struct RequestSigner {
    credentials: Credentials,
    region: String,
}

impl RequestSigner {
    pub fn new(credentials: Credentials, region: String) -> Self {
        Self { credentials, region }
    }

    pub fn sign(&self, method: &Method, url: &Url, headers: &mut HeaderMap, body: &[u8], now: OffsetDateTime) {
        let now = now.to_offset(time::UtcOffset::UTC);
        let time = now
            .format(format_description!("[year][month][day]T[hour][minute][second]Z"))
            .expect("a time has a plain form");
        let day = &time[..8];
        let body_hash = hash_of(body);
        headers.insert(DATE, plain(&time));
        headers.insert(CONTENT_HASH, plain(&body_hash));

        let (fields, names) = signed_fields(url, headers);
        let path = url.path();
        let query = url.query().unwrap_or_default();
        let request = format!("{method}\n{path}\n{query}\n{fields}\n{names}\n{body_hash}");
        let scope = format!("{day}/{}/{SERVICE}/{SCOPE_END}", self.region);
        let text = format!("{ALGORITHM}\n{time}\n{scope}\n{}", hash_of(request.as_bytes()));
        let signature = hex::encode(mac(self.key_of(day).as_ref(), &text).as_ref());
        let authorization = format!(
            "{ALGORITHM} Credential={}/{scope},SignedHeaders={names},Signature={signature}",
            self.credentials.access_key_id
        );
        let mut authorization = plain(&authorization);
        authorization.set_sensitive(true);
        headers.insert(header::AUTHORIZATION, authorization);
    }

    fn key_of(&self, day: &str) -> hmac::Tag {
        let secret = Zeroizing::new(format!("AWS4{}", self.credentials.secret_access_key.as_str()));
        let first = mac(secret.as_bytes(), day);
        [self.region.as_str(), SERVICE, SCOPE_END].iter().fold(first, |key, part| mac(key.as_ref(), part))
    }
}

fn signed_fields(url: &Url, headers: &HeaderMap) -> (String, String) {
    let host = &url[Position::BeforeHost..Position::AfterPort];
    let mut signed: Vec<(&str, String)> = headers
        .iter()
        .map(|(name, value)| (name.as_str(), String::from_utf8_lossy(value.as_bytes()).trim().to_owned()))
        .collect();
    signed.push(("host", host.to_owned()));
    signed.sort();
    let mut fields = String::new();
    for (name, value) in &signed {
        writeln!(fields, "{name}:{value}").expect("text can be extended");
    }

    let names: Vec<_> = signed.iter().map(|(name, _)| *name).collect();
    (fields, names.join(";"))
}

fn hash_of(content: &[u8]) -> String {
    hex::encode(digest::digest(&digest::SHA256, content).as_ref())
}

fn mac(key: &[u8], text: &str) -> hmac::Tag {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), text.as_bytes())
}

fn plain(text: &str) -> HeaderValue {
    HeaderValue::from_str(text).expect("the settings allow only printable characters")
}
