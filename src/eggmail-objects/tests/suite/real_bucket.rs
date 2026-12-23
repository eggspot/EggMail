use std::env;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::SystemClock;
use eggmail_http_client::{HttpClient, HttpClientOptions, Url};
use eggmail_objects::{Bucket, BucketOptions, Credentials, RequestSigner};
use eggmail_testkit::Random;
use rustls::RootCertStore;
use time::OffsetDateTime;

const ENDPOINT: &str = "EGGMAIL_TEST_BUCKET_ENDPOINT";
const LARGE_OBJECT_BYTES: usize = 6 * 1024 * 1024;

fn setting(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("{ENDPOINT} is set, so {name} has to be set too"))
}

fn real_bucket() -> Option<Bucket> {
    let endpoint = env::var(ENDPOINT).ok().filter(|endpoint| !endpoint.is_empty())?;
    let mut roots = RootCertStore::empty();
    roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
    let http = HttpClient::start(roots, HttpClientOptions::default()).expect("a client");
    let credentials = Credentials {
        access_key_id: setting("EGGMAIL_TEST_BUCKET_ACCESS_KEY_ID"),
        secret_access_key: setting("EGGMAIL_TEST_BUCKET_SECRET_ACCESS_KEY").into(),
    };
    let region = env::var("EGGMAIL_TEST_BUCKET_REGION").unwrap_or_else(|_| "auto".to_owned());
    let options = BucketOptions {
        endpoint: Url::parse(&endpoint).expect("a URL"),
        name: setting("EGGMAIL_TEST_BUCKET_NAME"),
        has_name_in_path: true,
        request_timeout: Duration::from_secs(60),
    };
    let signer = RequestSigner::new(credentials, region);
    Some(Bucket::new(http, signer, Arc::new(SystemClock), &options).expect("a bucket"))
}

async fn keys_below(bucket: &Bucket, prefix: &str) -> Vec<String> {
    let (mut keys, mut next) = (Vec::new(), None);
    loop {
        let page = bucket.list(prefix, next.as_deref()).await.expect("a page");
        keys.extend(page.objects.into_iter().map(|object| object.key));
        next = page.next;
        if next.is_none() {
            keys.sort();
            return keys;
        }
    }
}

#[tokio::test]
async fn a_real_bucket_stores_lists_and_deletes_like_the_one_of_the_tests() {
    let Some(bucket) = real_bucket() else {
        return;
    };
    let started = OffsetDateTime::now_utc();
    let prefix = format!("eggmail-test/{}/", started.unix_timestamp_nanos());
    let large = Random::new(1).bytes(LARGE_OBJECT_BYTES);
    let mut objects = [
        (format!("{prefix}ü & <b>+.eml"), b"content".to_vec()),
        (format!("{prefix}empty"), Vec::new()),
        (format!("{prefix}large"), large),
    ];
    objects.sort();
    let keys: Vec<_> = objects.iter().map(|(key, _)| key.clone()).collect();
    assert_eq!(bucket.get(&keys[0], LARGE_OBJECT_BYTES).await.expect("an answer"), None);

    for (key, content) in &objects {
        bucket.put(key, content.clone().into()).await.expect("stored");
        let read = bucket.get(key, LARGE_OBJECT_BYTES).await.expect("an answer").expect("the object is there");
        assert!(read == content.as_slice(), "{key} came back changed");
    }

    assert_eq!(keys_below(&bucket, &prefix).await, keys);
    let page = bucket.list(&prefix, None).await.expect("a page");
    for object in page.objects {
        assert!((object.modified_at - started).abs() < time::Duration::minutes(15), "{object:?}");
    }

    for key in &keys {
        bucket.delete(key).await.expect("deleted");
        bucket.delete(key).await.expect("deleting twice is no error");
    }

    assert!(keys_below(&bucket, &prefix).await.is_empty());
}
