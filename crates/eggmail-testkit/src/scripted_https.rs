use std::future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::BoxFuture;
use eggmail_core::https::{HttpsClient, HttpsError, HttpsMethod, HttpsRequest, HttpsResponse, ResponseBody};

type Answer = Result<HttpsResponse, HttpsError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedRequest {
    pub method: HttpsMethod,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl RecordedRequest {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_str())
    }
}

pub struct ScriptedHttps {
    script: Mutex<Script>,
}

struct Script {
    answer: Arc<dyn Fn(&RecordedRequest) -> Answer + Send + Sync>,
    delay: Option<Duration>,
    requests: Vec<RecordedRequest>,
}

impl ScriptedHttps {
    pub fn answering(answer: impl Fn(&RecordedRequest) -> Answer + Send + Sync + 'static) -> Arc<Self> {
        let script = Script { answer: Arc::new(answer), delay: Some(Duration::ZERO), requests: Vec::new() };
        Arc::new(Self { script: Mutex::new(script) })
    }

    pub fn answer_with(&self, answer: impl Fn(&RecordedRequest) -> Answer + Send + Sync + 'static) {
        self.lock().answer = Arc::new(answer);
    }

    pub fn answer_after(&self, delay: Duration) {
        self.lock().delay = Some(delay);
    }

    pub fn never_answer(&self) {
        self.lock().delay = None;
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.lock().requests.clone()
    }

    pub fn request_count(&self) -> usize {
        self.lock().requests.len()
    }

    fn lock(&self) -> MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn start(&self, request: &HttpsRequest<'_>) -> (Option<Duration>, Answer) {
        let header = |(name, value): &(&str, &str)| ((*name).to_owned(), (*value).to_owned());
        let recorded = RecordedRequest {
            method: request.method,
            url: request.url.to_string(),
            headers: request.headers.iter().map(header).collect(),
            body: request.body.to_vec(),
        };
        let mut script = self.lock();
        script.requests.push(recorded.clone());
        let (answer, delay) = (Arc::clone(&script.answer), script.delay);
        drop(script);
        (delay, answer(&recorded).map(|response| limited(response, request.max_response_bytes)))
    }
}

impl HttpsClient for ScriptedHttps {
    fn send<'a>(&'a self, request: HttpsRequest<'a>) -> BoxFuture<'a, Answer> {
        Box::pin(async move {
            let (delay, answer) = self.start(&request);
            match delay {
                Some(Duration::ZERO) => answer,
                Some(delay) => {
                    tokio::time::sleep(delay).await;
                    answer
                }
                None => future::pending().await,
            }
        })
    }
}

fn limited(response: HttpsResponse, max_bytes: usize) -> HttpsResponse {
    match &response.body {
        ResponseBody::Complete(body) if body.len() > max_bytes => {
            HttpsResponse { body: ResponseBody::TooLarge, ..response }
        }
        _ => response,
    }
}

pub fn https_response(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> HttpsResponse {
    HttpsResponse {
        status,
        content_type: (!content_type.is_empty()).then(|| content_type.to_owned()),
        body: ResponseBody::Complete(body.into()),
    }
}
