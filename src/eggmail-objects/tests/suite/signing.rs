use eggmail_http_client::{HeaderMap, HeaderName, HeaderValue, Method, Url, header};
use eggmail_objects::{Credentials, RequestSigner};
use time::macros::datetime;

const HOST: &str = "https://examplebucket.s3.amazonaws.com";
const KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

fn signer() -> RequestSigner {
    let secret_access_key = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".to_owned().into();
    let credentials = Credentials { access_key_id: KEY_ID.to_owned(), secret_access_key };
    RequestSigner::new(credentials, "us-east-1".to_owned())
}

type PublishedExample =
    (Method, &'static str, &'static [(&'static str, &'static str)], &'static str, &'static str, &'static str);

#[test]
fn the_published_examples_get_their_published_signatures() {
    let cases: [PublishedExample; 4] = [
        (
            Method::GET,
            "/test.txt",
            &[("range", "bytes=0-9")],
            "",
            "host;range;x-amz-content-sha256;x-amz-date",
            "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
        ),
        (
            Method::PUT,
            "/test%24file.text",
            &[("date", "Fri, 24 May 2013 00:00:00 GMT"), ("x-amz-storage-class", "REDUCED_REDUNDANCY")],
            "Welcome to Amazon S3.",
            "date;host;x-amz-content-sha256;x-amz-date;x-amz-storage-class",
            "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd",
        ),
        (
            Method::GET,
            "/?lifecycle=",
            &[],
            "",
            "host;x-amz-content-sha256;x-amz-date",
            "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543",
        ),
        (
            Method::GET,
            "/?max-keys=2&prefix=J",
            &[],
            "",
            "host;x-amz-content-sha256;x-amz-date",
            "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7",
        ),
    ];
    for (method, target, fields, body, names, signature) in cases {
        let url = Url::parse(&format!("{HOST}{target}")).expect("a URL");
        let mut headers: HeaderMap = fields
            .iter()
            .map(|(name, value)| (HeaderName::from_static(name), HeaderValue::from_str(value).expect("a value")))
            .collect();
        signer().sign(&method, &url, &mut headers, body.as_bytes(), datetime!(2013-05-24 0:00 UTC));
        let expected = format!(
            "AWS4-HMAC-SHA256 Credential={KEY_ID}/20130524/us-east-1/s3/aws4_request,SignedHeaders={names},\
             Signature={signature}"
        );
        assert_eq!(headers[header::AUTHORIZATION], expected.as_str(), "{target}");
    }
}

#[test]
fn the_time_is_written_in_utc_and_the_signature_is_not_shown_in_logs() {
    let url = Url::parse(HOST).expect("a URL");
    let mut headers = HeaderMap::new();
    signer().sign(&Method::GET, &url, &mut headers, b"", datetime!(2013-05-24 1:30 +2));
    assert_eq!(headers["x-amz-date"], "20130523T233000Z");
    let shown = format!("{headers:?}");
    assert!(!shown.contains("Signature="), "{shown}");
}
