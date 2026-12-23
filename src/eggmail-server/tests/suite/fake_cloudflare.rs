use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_http_client::{HttpClient, HttpClientOptions, Url};
use eggmail_server::tls::acme::cloudflare::{CloudflareOptions, CloudflareRecords};
use eggmail_server::tls::acme::error::AcmeError;
use eggmail_testkit::{LoopbackHttp, ReceivedCall, http_response};
use rustls::RootCertStore;
use serde_json::{Value, json};

pub(crate) const TOKEN: &str = "cf-test-token-0123456789abcdef";
pub(crate) const ZONES: &str = "zones";
pub(crate) const LIST: &str = "records.list";
pub(crate) const CREATE: &str = "records.create";
pub(crate) const DELETE: &str = "records.delete";
pub(crate) const FIRST_RETRY: Duration = Duration::from_millis(20);

const API_PATH: &str = "/client/v4/";
const NO_ANSWER: u16 = 0;

#[derive(Debug, Clone)]
pub(crate) struct CloudflareCall {
    pub(crate) route: &'static str,
    pub(crate) path: String,
    pub(crate) authorization: Option<String>,
    pub(crate) body: Value,
    pub(crate) status: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TxtRecord {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) content: String,
}

#[derive(Debug, Clone)]
pub(crate) struct TokenRights {
    pub(crate) reads_zones: bool,
    pub(crate) edits_dns: bool,
    pub(crate) only_zone: Option<String>,
}

impl Default for TokenRights {
    fn default() -> Self {
        Self { reads_zones: true, edits_dns: true, only_zone: None }
    }
}

pub(crate) enum RecordChange<'a> {
    Created { name: &'a str, content: &'a str },
    Deleted { name: &'a str },
}

struct Zone {
    id: String,
    name: String,
    status: String,
    records: Vec<TxtRecord>,
}

struct Script {
    route: &'static str,
    calls_before: usize,
    is_applied_first: bool,
    answer: Option<String>,
}

type OnChange = dyn Fn(RecordChange<'_>) + Send;

#[derive(Default)]
struct State {
    zones: Vec<Zone>,
    tokens: HashMap<String, TokenRights>,
    scripts: Vec<Script>,
    calls: Vec<CloudflareCall>,
    last_id: u32,
    max_per_page: Option<usize>,
    on_change: Option<Box<OnChange>>,
}

pub(crate) struct FakeCloudflare {
    server: LoopbackHttp,
    state: Arc<Mutex<State>>,
}

impl FakeCloudflare {
    pub(crate) async fn start() -> Self {
        let state = Arc::new(Mutex::new(State::default()));
        state_of(&state).tokens.insert(TOKEN.to_owned(), TokenRights::default());
        let answering = Arc::clone(&state);
        let server = LoopbackHttp::answering_with(move |call| state_of(&answering).answer(call)).await;
        Self { server, state }
    }

    pub(crate) async fn with_zone(name: &str) -> Self {
        let cloudflare = Self::start().await;
        cloudflare.add_zone(name);
        cloudflare
    }

    pub(crate) fn options(&self) -> CloudflareOptions {
        CloudflareOptions {
            api_url: self.server.url(API_PATH),
            first_retry: FIRST_RETRY,
            request_timeout: Duration::from_millis(500),
            ..CloudflareOptions::default()
        }
    }

    pub(crate) fn records(&self) -> CloudflareRecords {
        self.records_with(TOKEN).expect("the token can be sent")
    }

    pub(crate) fn records_with(&self, token: &str) -> Result<CloudflareRecords, AcmeError> {
        CloudflareRecords::new(http_client(), token, self.options())
    }

    pub(crate) fn add_zone(&self, name: &str) -> String {
        self.add_zone_with_status(name, "active")
    }

    pub(crate) fn add_zone_with_status(&self, name: &str, status: &str) -> String {
        let mut state = self.state();
        let id = state.next_id();
        let zone = Zone { id: id.clone(), name: name.to_owned(), status: status.to_owned(), records: Vec::new() };
        state.zones.push(zone);
        id
    }

    pub(crate) fn add_token(&self, token: &str, rights: TokenRights) {
        self.state().tokens.insert(token.to_owned(), rights);
    }

    pub(crate) fn add_record(&self, zone: &str, name: &str, content: &str) -> String {
        let mut state = self.state();
        let id = state.next_id();
        let record = TxtRecord { id: id.clone(), name: name.to_owned(), content: content.to_owned() };
        state.zone_named(zone).records.push(record);
        id
    }

    pub(crate) fn tell_of_changes(&self, on_change: impl Fn(RecordChange<'_>) + Send + 'static) {
        self.state().on_change = Some(Box::new(on_change));
    }

    pub(crate) fn limit_pages_to(&self, records: usize) {
        self.state().max_per_page = Some(records);
    }

    pub(crate) fn zone_id(&self, name: &str) -> String {
        self.state().zone_named(name).id.clone()
    }

    pub(crate) fn records_in(&self, zone: &str) -> Vec<TxtRecord> {
        self.state().zone_named(zone).records.clone()
    }

    pub(crate) fn record_count(&self) -> usize {
        self.state().zones.iter().map(|zone| zone.records.len()).sum()
    }

    pub(crate) fn resolver(&self) -> impl Fn(&str) -> Vec<String> + Send + use<> {
        let state = Arc::clone(&self.state);
        move |name| {
            let state = state_of(&state);
            let records = state.zones.iter().flat_map(|zone| &zone.records);
            records.filter(|record| record.name == name).map(|record| record.content.clone()).collect()
        }
    }

    pub(crate) fn calls(&self) -> Vec<CloudflareCall> {
        self.state().calls.clone()
    }

    pub(crate) fn calls_of(&self, route: &str) -> Vec<CloudflareCall> {
        self.calls().into_iter().filter(|call| call.route == route).collect()
    }

    pub(crate) fn count(&self, route: &str) -> usize {
        self.calls_of(route).len()
    }

    pub(crate) fn answer(&self, route: &'static str, times: usize, answer: Option<String>) {
        for _ in 0..times {
            self.add_script(route, 0, false, answer.clone());
        }
    }

    pub(crate) fn lose_answer(&self, route: &'static str) {
        self.add_script(route, 0, true, Some(http_response(502, "<html>502</html>")));
    }

    pub(crate) fn fail(&self, route: &'static str, times: usize, status: u16, code: i64, message: &str) {
        self.answer(route, times, Some(refusal(status, code, message)));
    }

    pub(crate) fn fail_after(&self, route: &'static str, calls_before: usize, status: u16, code: i64, message: &str) {
        self.add_script(route, calls_before, false, Some(refusal(status, code, message)));
    }

    fn add_script(&self, route: &'static str, calls_before: usize, is_applied_first: bool, answer: Option<String>) {
        self.state().scripts.push(Script { route, calls_before, is_applied_first, answer });
    }

    fn state(&self) -> MutexGuard<'_, State> {
        state_of(&self.state)
    }
}

impl State {
    fn next_id(&mut self) -> String {
        self.last_id += 1;
        format!("{:032x}", self.last_id)
    }

    fn zone_named(&mut self, name: &str) -> &mut Zone {
        self.zones.iter_mut().find(|zone| zone.name == name).expect("a zone the test added")
    }

    fn take_script(&mut self, route: &str) -> Option<Script> {
        let index = self.scripts.iter().position(|script| script.route == route)?;
        let script = &mut self.scripts[index];
        if script.calls_before > 0 {
            script.calls_before -= 1;
            return None;
        }

        Some(self.scripts.remove(index))
    }

    fn answer(&mut self, call: &ReceivedCall) -> Option<String> {
        let mut request_line = call.request_line.split(' ');
        let method = request_line.next().unwrap_or_default();
        let path = request_line.next().unwrap_or_default();
        let url = Url::parse(&format!("http://api.test{path}")).expect("a path");
        let api_path = url.path().strip_prefix(API_PATH).unwrap_or_default();
        let parts: Vec<&str> = api_path.split('/').collect();
        let route = route_of(method, &parts);
        let body = serde_json::from_slice(&call.body).unwrap_or_default();
        let authorization = call.header("authorization").map(str::to_owned);

        let script = self.take_script(route);
        let real = if script.as_ref().is_none_or(|script| script.is_applied_first) {
            Some(self.handle(route, &parts, &url, authorization.as_deref(), &body))
        } else {
            None
        };
        let answer = script.map_or(real, |script| script.answer);
        let status = answer.as_deref().and_then(|answer| answer.split(' ').nth(1)?.parse().ok()).unwrap_or(NO_ANSWER);
        self.calls.push(CloudflareCall { route, path: path.to_owned(), authorization, body, status });
        answer
    }

    fn handle(
        &mut self,
        route: &str,
        parts: &[&str],
        url: &Url,
        authorization: Option<&str>,
        body: &Value,
    ) -> String {
        let token = authorization.and_then(|value| value.strip_prefix("Bearer "));
        let Some(rights) = token.and_then(|token| self.tokens.get(token)).cloned() else {
            return refusal(403, 9109, "Invalid access token");
        };
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        if route == ZONES {
            return self.list_zones(&rights, &query);
        }

        let zone_id = parts.get(1).copied().unwrap_or_default();
        let Some(index) = self.zones.iter().position(|zone| zone.id == zone_id) else {
            return refusal(404, 7003, "Could not route to the zone, perhaps your object identifier is invalid?");
        };
        let is_allowed = rights.only_zone.is_none_or(|only| only == zone_id) && (rights.edits_dns || route == LIST);
        if !is_allowed {
            return refusal(403, 10000, "Authentication error");
        }

        match route {
            LIST => self.list_records(index, &query),
            CREATE => self.create_record(index, body),
            DELETE => self.delete_record(index, parts.get(3).copied().unwrap_or_default()),
            _ => refusal(404, 7000, "No route for that URI"),
        }
    }

    fn list_zones(&self, rights: &TokenRights, query: &HashMap<String, String>) -> String {
        if !rights.reads_zones {
            return refusal(403, 9109, "Unauthorized to access requested resource");
        }

        let is_asked = |zone: &&Zone| {
            rights.only_zone.as_ref().is_none_or(|only| *only == zone.id)
                && query.get("name").is_none_or(|name| *name == zone.name)
                && query.get("status").is_none_or(|status| *status == zone.status)
        };
        let describe = |zone: &Zone| json!({ "id": zone.id, "name": zone.name, "status": zone.status });
        http_response(200, &envelope(self.zones.iter().filter(is_asked).map(describe).collect()).to_string())
    }

    fn list_records(&self, zone: usize, query: &HashMap<String, String>) -> String {
        let is_asked = |record: &&TxtRecord| query.get("name").is_none_or(|name| *name == record.name);
        let all: Vec<_> = self.zones[zone].records.iter().filter(is_asked).map(record_json).collect();
        let number = |key: &str| query.get(key).and_then(|text| text.parse::<usize>().ok());
        let per_page = number("per_page").unwrap_or(100).min(self.max_per_page.unwrap_or(usize::MAX));
        let page = number("page").unwrap_or(1);
        let shown = all.iter().skip((page - 1) * per_page).take(per_page).cloned().collect();
        let mut answer = envelope(shown);
        answer["result_info"] = json!({ "page": page, "total_pages": all.len().div_ceil(per_page).max(1) });
        http_response(200, &answer.to_string())
    }

    fn create_record(&mut self, zone: usize, body: &Value) -> String {
        let (Some(name), Some(content)) = (body["name"].as_str(), body["content"].as_str()) else {
            return refusal(400, 9207, "Request body is invalid.");
        };
        let zone_name = &self.zones[zone].name;
        if name != zone_name && !name.ends_with(&format!(".{zone_name}")) {
            return refusal(400, 9005, "The name is not within the zone");
        }

        let is_same = |record: &TxtRecord| record.name == name && record.content == content;
        if self.zones[zone].records.iter().any(is_same) {
            return refusal(400, 81058, "An identical record already exists.");
        }

        let record = TxtRecord { id: self.next_id(), name: name.to_owned(), content: content.to_owned() };
        let answer = envelope(record_json(&record));
        if let Some(on_change) = &self.on_change {
            on_change(RecordChange::Created { name, content });
        }

        self.zones[zone].records.push(record);
        http_response(200, &answer.to_string())
    }

    fn delete_record(&mut self, zone: usize, id: &str) -> String {
        let records = &mut self.zones[zone].records;
        let Some(index) = records.iter().position(|record| record.id == id) else {
            return refusal(404, 81044, "Record does not exist.");
        };
        let removed = records.remove(index);
        if let Some(on_change) = &self.on_change {
            on_change(RecordChange::Deleted { name: &removed.name });
        }

        http_response(200, &envelope(json!({ "id": removed.id })).to_string())
    }
}

pub(crate) fn http_client() -> HttpClient {
    HttpClient::start(RootCertStore::empty(), HttpClientOptions::default()).expect("the client starts")
}

pub(crate) fn envelope(result: Value) -> Value {
    json!({ "success": true, "errors": [], "messages": [], "result": result })
}

pub(crate) fn refusal(status: u16, code: i64, message: &str) -> String {
    let errors = json!([{ "code": code, "message": message }]);
    http_response(status, &json!({ "success": false, "errors": errors, "result": null }).to_string())
}

pub(crate) fn asking_to_wait(answer: &str, retry_after: impl std::fmt::Display) -> String {
    answer.replacen("\r\n", &format!("\r\nRetry-After: {retry_after}\r\n"), 1)
}

fn record_json(record: &TxtRecord) -> Value {
    let content = format!("\"{}\"", record.content);
    json!({ "id": record.id, "type": "TXT", "name": record.name, "content": content, "ttl": 60 })
}

fn route_of(method: &str, parts: &[&str]) -> &'static str {
    match (method, parts) {
        ("GET", ["zones"]) => ZONES,
        ("GET", ["zones", _, "dns_records"]) => LIST,
        ("POST", ["zones", _, "dns_records"]) => CREATE,
        ("DELETE", ["zones", _, "dns_records", _]) => DELETE,
        _ => "unknown",
    }
}

fn state_of(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}
