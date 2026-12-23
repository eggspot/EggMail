use std::future::ready;
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock as _};
use eggmail_http_client::{HostResolver, HttpClient, HttpClientOptions, Url};
use eggmail_objects::{
    Bucket, BucketOptions, Credentials, ObjectStorageError, ObjectSummary, RequestSigner,
};
use eggmail_testkit::{FakeBucket, LoopbackHttp, ManualClock, http_response};
use rustls::RootCertStore;
use time::macros::datetime;

const MAX_BYTES: usize = 1024;
const KEY: &str = "mail/0199/ü & <b>+.eml";

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::starting_at(datetime!(2026-10-12 12:30 UTC)))
}

fn options(endpoint: &str) -> BucketOptions {
    BucketOptions {
        endpoint: Url::parse(endpoint).expect("a URL"),
        name: FakeBucket::NAME.to_owned(),
        has_name_in_path: true,
        request_timeout: Duration::from_secs(30),
    }
}

struct EveryHostIsHere;

impl HostResolver for EveryHostIsHere {
    fn resolve<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(ready(Ok(vec![Ipv4Addr::LOCALHOST.into()])))
    }
}

fn open(options: &BucketOptions) -> Bucket {
    let resolver = Arc::new(EveryHostIsHere);
    let http = HttpClient::start_with_resolver(RootCertStore::empty(), HttpClientOptions::default(), resolver);
    let http = http.expect("a client");
    let credentials =
        Credentials { access_key_id: "key".to_owned(), secret_access_key: "secret".to_owned().into() };
    Bucket::new(http, RequestSigner::new(credentials, "auto".to_owned()), clock(), options).expect("a bucket")
}

async fn failure_of(answer: impl Into<String>) -> (ObjectStorageError, usize) {
    let server = LoopbackHttp::answering(answer).await;
    let error = open(&options(&server.url("/"))).get(KEY, MAX_BYTES).await.expect_err("nothing was read");
    (error, server.call_count())
}

#[tokio::test]
async fn an_object_is_stored_read_listed_and_deleted() {
    let clock = clock();
    let fake = FakeBucket::start(Arc::clone(&clock)).await;
    let bucket = open(&options(&fake.endpoint()));
    assert_eq!(bucket.get(KEY, MAX_BYTES).await.expect("an answer"), None);
    bucket.put(KEY, "content".into()).await.expect("stored");
    assert_eq!(fake.keys(), [KEY]);
    assert_eq!(bucket.get(KEY, MAX_BYTES).await.expect("an answer"), Some("content".into()));
    let page = bucket.list("mail/", None).await.expect("a page");
    assert_eq!(page.objects, [ObjectSummary { key: KEY.to_owned(), modified_at: clock.now(), size: 7 }]);
    assert_eq!(page.next, None);
    assert!(bucket.list("inbound/", None).await.expect("a page").objects.is_empty());

    for _ in 0..2 {
        bucket.delete(KEY).await.expect("deleting twice is no error");
    }

    assert!(fake.keys().is_empty());
}

#[tokio::test]
async fn a_long_list_comes_in_pages() {
    let fake = FakeBucket::start(clock()).await;
    fake.limit_pages_to(2);
    let keys = ["mail/1", "mail/2", "mail/3", "mail/4", "mail/5"];
    for key in keys {
        fake.insert(key, b"x");
    }

    let bucket = open(&options(&fake.endpoint()));
    let (mut found, mut next, mut pages) = (Vec::new(), None, 0);
    loop {
        let page = bucket.list("mail/", next.as_deref()).await.expect("a page");
        found.extend(page.objects.into_iter().map(|object| object.key));
        pages += 1;
        next = page.next;
        if next.is_none() {
            break;
        }
    }

    assert_eq!((found, pages), (keys.map(str::to_owned).to_vec(), 3));
}

#[tokio::test]
async fn an_object_over_the_limit_is_not_read() {
    let fake = FakeBucket::start(clock()).await;
    fake.insert("a", &[b'x'; 11]);
    let bucket = open(&options(&fake.endpoint()));
    assert!(bucket.get("a", 11).await.expect("an answer").is_some());
    let error = bucket.get("a", 10).await.expect_err("too large");
    assert!(matches!(error, ObjectStorageError::TooLarge { max_bytes: 10 }), "{error}");
}

#[tokio::test]
async fn a_busy_storage_is_asked_three_times() {
    for status in [500, 503, 429, 408] {
        let (error, calls) = failure_of(http_response(status, "")).await;
        assert!(error.is_temporary(), "{status}: {error}");
        assert_eq!(calls, 3, "{status}");
    }
}

#[tokio::test]
async fn a_storage_that_recovers_gives_its_answer() {
    let calls = AtomicUsize::new(0);
    let server = LoopbackHttp::answering_with(move |_| {
        let is_first = calls.fetch_add(1, Ordering::SeqCst) == 0;
        Some(if is_first { http_response(503, "") } else { http_response(200, "content") })
    })
    .await;
    let content = open(&options(&server.url("/"))).get(KEY, MAX_BYTES).await;
    assert_eq!(content.expect("the second answer"), Some("content".into()));
}

#[tokio::test]
async fn a_refusal_is_final_and_names_its_code() {
    for (status, code) in [(403, "AccessDenied"), (404, "NoSuchBucket"), (400, "InvalidRequest")] {
        let (error, calls) = failure_of(http_response(status, &format!("<Error><Code>{code}</Code></Error>"))).await;
        assert!(!error.is_temporary() && error.to_string().contains(code), "{error}");
        assert_eq!(calls, 1, "{code}");
    }

    let (error, _) = failure_of(http_response(403, "no document")).await;
    assert_eq!(error.to_string(), "the object storage refused the request (HTTP 403)");
}

#[tokio::test]
async fn a_storage_that_never_answers_is_given_up() {
    let server = LoopbackHttp::answering_with(|_| None).await;
    let options = BucketOptions { request_timeout: Duration::from_millis(20), ..options(&server.url("/")) };
    let error = open(&options).put(KEY, "content".into()).await.expect_err("no answer");
    assert!(matches!(error, ObjectStorageError::TimedOut), "{error}");
}

#[tokio::test]
async fn a_list_that_cannot_be_read_is_an_error() {
    for document in [
        "",
        "<ListBucketResult>",
        "<Other></Other>",
        "<ListBucketResult><IsTruncated>true</IsTruncated></ListBucketResult>",
        "<ListBucketResult><Contents><Key>a</Key></Contents></ListBucketResult>",
        "<!DOCTYPE x><ListBucketResult></ListBucketResult>",
    ] {
        let server = LoopbackHttp::answering(http_response(200, document)).await;
        let error = open(&options(&server.url("/"))).list("", None).await.expect_err(document);
        assert!(matches!(error, ObjectStorageError::UnreadableAnswer), "{document}: {error}");
    }
}

#[tokio::test]
async fn the_bucket_is_named_in_the_path_or_in_the_host() {
    let server = LoopbackHttp::answering(http_response(200, "")).await;
    let below_a_path = options(&server.url("/storage/"));
    open(&below_a_path).put("a/b", "content".into()).await.expect("stored");
    let port = server.address.port();
    let in_the_host = BucketOptions {
        endpoint: Url::parse(&format!("http://storage.test:{port}/")).expect("a URL"),
        has_name_in_path: false,
        ..below_a_path
    };
    open(&in_the_host).put("a/b", "content".into()).await.expect("stored");
    let calls = server.calls();
    assert_eq!(calls[0].request_line, "PUT /storage/mail-bodies/a/b HTTP/1.1");
    assert_eq!(calls[0].header("host"), Some(format!("127.0.0.1:{port}").as_str()));
    assert_eq!(calls[1].request_line, "PUT /a/b HTTP/1.1");
    assert_eq!(calls[1].header("host"), Some(format!("mail-bodies.storage.test:{port}").as_str()));
}
