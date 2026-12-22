use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_http_client::header::{AUTHORIZATION, CONTENT_TYPE};
use eggmail_http_client::{
    Bytes, HeaderMap, HeaderValue, HttpClient, HttpError, HttpRequest, Method, Reach, StatusCode, Url,
};
use serde_json::{Value, json};

use super::error::AcmeError;
use super::transport::wait_asked_by;
use crate::settings::tls::AcmeSettings;

const API_URL: &str = "https://api.cloudflare.com/client/v4/";
const MAX_ATTEMPTS: u32 = 3;
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
const MAX_RECORD_PAGES: u64 = 20;
const RECORDS_PER_PAGE: &str = "100";
const RECORD_TTL_SECONDS: u32 = 60;
const RECORD_EXISTS_CODES: [i64; 2] = [81057, 81058];
const MAX_ID_LENGTH: usize = 64;
const MAX_SHOWN_PROBLEMS: usize = 3;
const MAX_SHOWN_LENGTH: usize = 200;

#[derive(Debug, Clone)]
pub struct CloudflareOptions {
    pub api_url: String,
    pub first_retry: Duration,
    pub longest_wait: Duration,
    pub request_timeout: Duration,
}

impl Default for CloudflareOptions {
    fn default() -> Self {
        Self {
            api_url: API_URL.to_owned(),
            first_retry: Duration::from_secs(1),
            longest_wait: Duration::from_secs(30),
            request_timeout: Duration::from_secs(100),
        }
    }
}

pub struct CloudflareRecords {
    http: HttpClient,
    token: String,
    options: CloudflareOptions,
    zones: Mutex<HashMap<String, String>>,
}

impl CloudflareRecords {
    pub fn new(http: HttpClient, token: &str, options: CloudflareOptions) -> Result<Self, AcmeError> {
        let token = token.trim();
        if token.is_empty() || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(AcmeError::new(
                "The Cloudflare API token is empty or contains characters that cannot be sent in an HTTP header \
                 (spaces, line breaks, non-ASCII): check Acme:CloudflareApiToken or the token file.",
            ));
        }

        Ok(Self { http, token: token.to_owned(), options, zones: Mutex::default() })
    }

    pub fn of_settings(settings: &AcmeSettings, http: HttpClient) -> Result<Option<Self>, AcmeError> {
        let token = match (&settings.cloudflare_token, &settings.cloudflare_token_file) {
            (Some(token), _) => token.clone(),
            (None, Some(file)) => std::fs::read_to_string(file).map_err(|error| {
                AcmeError::new(format!("Acme:CloudflareApiTokenFile '{}' cannot be read: {error}", file.display()))
            })?,
            (None, None) => return Ok(None),
        };
        Self::new(http, &token, CloudflareOptions::default()).map(Some)
    }

    pub async fn create(&self, name: &str, value: &str) -> Result<String, AcmeError> {
        const ACTION: &str = "create the TXT record";
        let name = name.trim().trim_end_matches('.').to_ascii_lowercase();
        let zone = self.zone_of(&name).await?;
        let record = json!({ "type": "TXT", "name": name, "content": value, "ttl": RECORD_TTL_SECONDS });
        let created = self.call(Method::POST, &records_path(&zone), &[], Some(&record), ACTION).await?;
        if created.has_succeeded() {
            let id = usable_id(&created.body["result"]["id"]).ok_or_else(|| {
                AcmeError::new(format!("Cloudflare: could not {ACTION}: the answer has no record id."))
            })?;
            return Ok(format!("{zone}/{id}"));
        }

        if created.has_problem(&RECORD_EXISTS_CODES)
            && let Some(existing) = self.find_record(&zone, &name, value).await?
        {
            return Ok(format!("{zone}/{existing}"));
        }

        if matches!(created.status, StatusCode::NOT_FOUND | StatusCode::FORBIDDEN) {
            self.zones().retain(|_, known| *known != zone);
        }

        Err(self.failure(&created, ACTION, ""))
    }

    pub async fn delete(&self, record: &str) -> Result<(), AcmeError> {
        const ACTION: &str = "delete the TXT record";
        let ids = record.split_once('/').filter(|(zone, id)| is_usable_id(zone) && is_usable_id(id));
        let (zone, id) = ids.ok_or_else(|| {
            AcmeError::new("Cloudflare: the TXT record handle is damaged, nothing was deleted.")
        })?;
        let path = format!("{}/{id}", records_path(zone));
        let deleted = self.call(Method::DELETE, &path, &[], None, ACTION).await?;
        if deleted.has_succeeded() || deleted.status == StatusCode::NOT_FOUND {
            Ok(())
        } else {
            Err(self.failure(&deleted, ACTION, ""))
        }
    }

    async fn zone_of(&self, name: &str) -> Result<String, AcmeError> {
        const ACTION: &str = "look up the zone";
        let mut candidate = if name.starts_with('_') { parent_of(name) } else { Some(name) };
        while let Some(zone_name) = candidate.filter(|name| name.contains('.')) {
            let known = self.zones().get(zone_name).cloned();
            if let Some(zone) = known {
                return Ok(zone);
            }

            let query = [("name", zone_name), ("status", "active")];
            let answer = self.call(Method::GET, "zones", &query, None, ACTION).await?;
            if !answer.has_succeeded() {
                let hint = " Check that Acme:CloudflareApiToken can read zones (Zone:Read) and edit DNS (DNS:Edit) \
                            for this domain.";
                return Err(self.failure(&answer, ACTION, hint));
            }

            let is_asked_zone =
                |zone: &&Value| zone["name"].as_str().is_some_and(|found| found.eq_ignore_ascii_case(zone_name));
            if let Some(id) = answer.results().find(is_asked_zone).and_then(|zone| usable_id(&zone["id"])) {
                self.zones().insert(zone_name.to_owned(), id.to_owned());
                return Ok(id.to_owned());
            }

            candidate = parent_of(zone_name);
        }

        Err(AcmeError::new(format!(
            "Cloudflare: no active zone found for {name} (does the API token have access?)"
        )))
    }

    async fn find_record(&self, zone: &str, name: &str, value: &str) -> Result<Option<String>, AcmeError> {
        const ACTION: &str = "list the TXT records";
        for page in 1..=MAX_RECORD_PAGES {
            let page_text = page.to_string();
            let query = [("type", "TXT"), ("name", name), ("per_page", RECORDS_PER_PAGE), ("page", &page_text)];
            let answer = self.call(Method::GET, &records_path(zone), &query, None, ACTION).await?;
            if !answer.has_succeeded() {
                return Err(self.failure(&answer, ACTION, ""));
            }

            let has_value =
                |record: &&Value| record["content"].as_str().is_some_and(|text| text.trim_matches('"') == value);
            if let Some(id) = answer.results().filter(has_value).find_map(|record| usable_id(&record["id"])) {
                return Ok(Some(id.to_owned()));
            }

            let pages = answer.body["result_info"]["total_pages"].as_u64().unwrap_or(0);
            if page >= pages {
                break;
            }
        }

        Ok(None)
    }

    async fn call(
        &self,
        method: Method,
        path: &str,
        query: &[(&str, &str)],
        body: Option<&Value>,
        action: &str,
    ) -> Result<Answer, AcmeError> {
        let url = self.url(path, query)?;
        let mut attempt = 1;
        loop {
            let answer = self.call_once(method.clone(), &url, body).await;
            let is_last = attempt >= MAX_ATTEMPTS;
            let wait = match answer {
                Ok(answer) if is_last || !answer.is_temporary() => return Ok(answer),
                Ok(answer) => match answer.retry_after {
                    Some(asked) if asked > self.options.longest_wait => return Ok(answer),
                    asked => asked,
                },
                Err(problem) if is_last => {
                    return Err(AcmeError::temporary(format!("Cloudflare: could not {action}: {problem}")));
                }
                Err(_) => None,
            };
            tokio::time::sleep(wait.unwrap_or(self.options.first_retry * (1 << (attempt - 1)))).await;
            attempt += 1;
        }
    }

    async fn call_once(&self, method: Method, url: &Url, body: Option<&Value>) -> Result<Answer, String> {
        let request = HttpRequest {
            method,
            url,
            headers: self.headers(),
            body: body.map(|body| Bytes::from(body.to_string())).unwrap_or_default(),
            reach: Reach::Anywhere,
        };
        let exchange = async {
            let response = self.http.send(request).await?;
            let (status, retry_after) = (response.status, wait_asked_by(&response));
            let content = response.body.read(MAX_ANSWER_BYTES).await?;
            let body = if content.is_complete { serde_json::from_slice(&content.bytes).ok() } else { None };
            Ok::<_, HttpError>(Answer { status, retry_after, body: body.unwrap_or_default() })
        };
        match tokio::time::timeout(self.options.request_timeout, exchange).await {
            Ok(answer) => answer.map_err(|error| self.without_token(&error.to_string())),
            Err(_) => Err("no answer in time".to_owned()),
        }
    }

    fn headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Ok(mut token) = HeaderValue::try_from(format!("Bearer {}", self.token)) {
            token.set_sensitive(true);
            headers.insert(AUTHORIZATION, token);
        }

        headers
    }

    fn url(&self, path: &str, query: &[(&str, &str)]) -> Result<Url, AcmeError> {
        let text = format!("{}/{path}", self.options.api_url.trim_end_matches('/'));
        let mut url =
            Url::parse(&text).map_err(|error| AcmeError::new(format!("Cloudflare: unusable API URL: {error}")))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }

        Ok(url)
    }

    fn failure(&self, answer: &Answer, action: &str, hint: &str) -> AcmeError {
        let problems: Vec<_> = answer.problems().take(MAX_SHOWN_PROBLEMS).map(description_of).collect();
        let detail = match (problems.is_empty(), answer.body.is_object()) {
            (false, _) => format!(", {}", problems.join("; ")),
            (true, true) => String::new(),
            (true, false) => ", the answer was not a Cloudflare JSON envelope".to_owned(),
        };
        let status = answer.status.as_u16();
        let long_wait = answer.retry_after.filter(|asked| answer.is_temporary() && *asked > self.options.longest_wait);
        let asked =
            long_wait.map(|wait| format!(" Cloudflare asks to wait {} seconds.", wait.as_secs())).unwrap_or_default();
        let message =
            self.without_token(&format!("Cloudflare: could not {action} (HTTP {status}{detail}).{hint}{asked}"));
        let error = if answer.is_temporary() { AcmeError::temporary(message) } else { AcmeError::new(message) };
        error.after(answer.retry_after)
    }

    fn without_token(&self, text: &str) -> String {
        text.replace(&self.token, "[token]")
    }

    fn zones(&self) -> MutexGuard<'_, HashMap<String, String>> {
        self.zones.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

struct Answer {
    status: StatusCode,
    retry_after: Option<Duration>,
    body: Value,
}

impl Answer {
    fn has_succeeded(&self) -> bool {
        self.status.is_success() && self.body.is_object() && self.body["success"] != Value::Bool(false)
    }

    fn is_temporary(&self) -> bool {
        self.status == StatusCode::TOO_MANY_REQUESTS || self.status.is_server_error()
    }

    fn results(&self) -> impl Iterator<Item = &Value> {
        self.body["result"].as_array().into_iter().flatten()
    }

    fn problems(&self) -> impl Iterator<Item = &Value> {
        self.body["errors"].as_array().into_iter().flatten().filter(|problem| problem.is_object())
    }

    fn has_problem(&self, codes: &[i64]) -> bool {
        self.problems().any(|problem| problem["code"].as_i64().is_some_and(|code| codes.contains(&code)))
    }
}

fn description_of(problem: &Value) -> String {
    let message: String = problem["message"]
        .as_str()
        .unwrap_or_default()
        .chars()
        .map(|c| if matches!(c, ' '..='~') { c } else { '?' })
        .take(MAX_SHOWN_LENGTH)
        .collect();
    match problem["code"].as_i64() {
        Some(code) => format!("{code}: {message}"),
        None => message,
    }
}

fn parent_of(name: &str) -> Option<&str> {
    name.split_once('.').map(|(_, parent)| parent)
}

fn records_path(zone: &str) -> String {
    format!("zones/{zone}/dns_records")
}

fn usable_id(id: &Value) -> Option<&str> {
    id.as_str().filter(|id| is_usable_id(id))
}

fn is_usable_id(id: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    (1..=MAX_ID_LENGTH).contains(&id.len()) && id.bytes().all(is_allowed)
}
