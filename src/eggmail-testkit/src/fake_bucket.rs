use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use aws_lc_rs::digest;
use eggmail_core::{Clock, hex};
use percent_encoding::percent_decode_str;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::loopback_http::{LoopbackHttp, ReceivedCall};
use crate::manual_clock::ManualClock;

const NAME: &str = "mail-bodies";
const DEFAULT_PAGE_SIZE: usize = 1000;

struct StoredObject {
    content: Vec<u8>,
    modified_at: OffsetDateTime,
}

struct State {
    clock: Arc<ManualClock>,
    objects: BTreeMap<String, StoredObject>,
    refusal: Option<(u16, &'static str)>,
    page_size: usize,
}

pub struct FakeBucket {
    pub server: LoopbackHttp,
    state: Arc<Mutex<State>>,
}

impl FakeBucket {
    pub const NAME: &'static str = NAME;

    pub async fn start(clock: Arc<ManualClock>) -> Self {
        let state = State { clock, objects: BTreeMap::new(), refusal: None, page_size: DEFAULT_PAGE_SIZE };
        let state = Arc::new(Mutex::new(state));
        let answered = Arc::clone(&state);
        let server = LoopbackHttp::answering_with_bytes(move |call| locked(&answered).answer(call)).await;
        Self { server, state }
    }

    pub fn endpoint(&self) -> String {
        self.server.url("/")
    }

    pub fn keys(&self) -> Vec<String> {
        locked(&self.state).objects.keys().cloned().collect()
    }

    pub fn content_of(&self, key: &str) -> Option<Vec<u8>> {
        locked(&self.state).objects.get(key).map(|object| object.content.clone())
    }

    pub fn insert(&self, key: &str, content: &[u8]) {
        locked(&self.state).insert(key, content);
    }

    pub fn remove(&self, key: &str) {
        locked(&self.state).objects.remove(key).expect("the object is in the bucket");
    }

    pub fn refuse_everything(&self, status: u16, code: &'static str) {
        locked(&self.state).refusal = Some((status, code));
    }

    pub fn work_again(&self) {
        locked(&self.state).refusal = None;
    }

    pub fn limit_pages_to(&self, objects: usize) {
        locked(&self.state).page_size = objects;
    }
}

impl State {
    fn answer(&mut self, call: &ReceivedCall) -> Vec<u8> {
        if let Some((status, code)) = self.refusal {
            return refusal(status, code);
        }

        if !is_signed(call) {
            return refusal(403, "SignatureDoesNotMatch");
        }

        let mut parts = call.request_line.split(' ');
        let method = parts.next().unwrap_or_default();
        let target = parts.next().unwrap_or_default();
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let in_bucket = decoded(path).strip_prefix(&format!("/{NAME}")).map(str::to_owned);
        let Some(in_bucket) = in_bucket else {
            return refusal(404, "NoSuchBucket");
        };
        let key = in_bucket.trim_start_matches('/');
        match (method, key) {
            ("GET", "") => self.list(query),
            ("GET", key) => match self.objects.get(key) {
                Some(object) => response(200, &object.content),
                None => refusal(404, "NoSuchKey"),
            },
            ("PUT", key) => {
                self.insert(key, &call.body);
                response(200, b"")
            }
            ("DELETE", key) => {
                self.objects.remove(key);
                b"HTTP/1.1 204 Answer\r\n\r\n".to_vec()
            }
            _ => refusal(405, "MethodNotAllowed"),
        }
    }

    fn insert(&mut self, key: &str, content: &[u8]) {
        let object = StoredObject { content: content.to_vec(), modified_at: self.clock.now() };
        self.objects.insert(key.to_owned(), object);
    }

    fn list(&self, query: &str) -> Vec<u8> {
        let parameter = |name: &str| {
            let pair = query.split('&').filter_map(|pair| pair.split_once('=')).find(|(known, _)| *known == name);
            pair.map(|(_, value)| decoded(value))
        };
        let prefix = parameter("prefix").unwrap_or_default();
        let after = parameter("continuation-token").map(|token| token.trim_start_matches("after+/=").to_owned());
        let is_wanted = |key: &str| key.starts_with(&prefix) && after.as_deref().is_none_or(|after| key > after);
        let wanted: Vec<_> = self.objects.iter().filter(|(key, _)| is_wanted(key)).collect();
        let page = &wanted[..wanted.len().min(self.page_size)];
        let contents: String = page.iter().map(|(key, object)| entry(key, object)).collect();
        let is_truncated = page.len() < wanted.len();
        let next = page.last().filter(|_| is_truncated).map_or_else(String::new, |(key, _)| {
            format!("<NextContinuationToken>after+/={}</NextContinuationToken>", escaped(key))
        });
        let document = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Name>{NAME}</Name>\
             <IsTruncated>{is_truncated}</IsTruncated>{next}{contents}</ListBucketResult>"
        );
        response(200, document.as_bytes())
    }
}

fn entry(key: &str, object: &StoredObject) -> String {
    let modified_at = object.modified_at.format(&Rfc3339).expect("a time has a text form");
    format!(
        "<Contents><Key>{}</Key><LastModified>{modified_at}</LastModified><Size>{}</Size></Contents>",
        escaped(key),
        object.content.len()
    )
}

fn is_signed(call: &ReceivedCall) -> bool {
    let hash = hex::encode(digest::digest(&digest::SHA256, &call.body).as_ref());
    let is_authorized =
        call.header("authorization").is_some_and(|authorization| authorization.starts_with("AWS4-HMAC-SHA256 "));
    is_authorized && call.header("x-amz-content-sha256") == Some(&hash)
}

fn decoded(text: &str) -> String {
    percent_decode_str(text).decode_utf8_lossy().into_owned()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn refusal(status: u16, code: &str) -> Vec<u8> {
    let document = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{code}</Code></Error>");
    response(status, document.as_bytes())
}

fn response(status: u16, content: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 {status} Answer\r\nContent-Length: {}\r\n\r\n", content.len());
    [head.as_bytes(), content].concat()
}

fn locked(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}
