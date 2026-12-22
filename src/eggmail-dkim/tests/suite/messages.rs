use std::sync::{Arc, LazyLock};

use eggmail_core::Clock;
use eggmail_dkim::{DkimResult, DkimSigner, DkimVerifier, SignerOptions, SigningKey, VerifierOptions, dns_record};
use eggmail_dns::DnsResolver;
use eggmail_testkit::{ManualClock, StaticDns};
use time::OffsetDateTime;
use time::macros::datetime;

pub(crate) const NOW: OffsetDateTime = datetime!(2026-10-12 12:00 UTC);
pub(crate) const KEY_NAME: &str = "sel._domainkey.example.com";
pub(crate) const HEAD: &str = "From: Alice <alice@example.com>\r\nTo: Bob <bob@example.net>\r\n\
    Date: Mon, 12 Oct 2026 12:00:00 +0000\r\nMessage-ID: <m1@example.com>\r\nMIME-Version: 1.0\r\n";

static KEY: LazyLock<SigningKey> = LazyLock::new(|| SigningKey::generate().expect("an RSA key"));
static OTHER_KEY: LazyLock<SigningKey> = LazyLock::new(|| SigningKey::generate().expect("an RSA key"));

pub(crate) fn key() -> &'static SigningKey {
    &KEY
}

pub(crate) fn other_key() -> &'static SigningKey {
    &OTHER_KEY
}

pub(crate) fn key_record(key: &SigningKey) -> String {
    dns_record::value(&key.public_key_base64().expect("a public key"))
}

pub(crate) fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::starting_at(NOW))
}

pub(crate) fn message() -> String {
    message_with_body("Hello,\r\n\r\nThis is the body.\r\n")
}

pub(crate) fn message_with_body(body: &str) -> String {
    format!(
        "Received: from client (client.example.org [192.0.2.7])\r\n\tby mx.example.com with ESMTP id abc123;\r\n\t\
         Mon, 12 Oct 2026 11:59:59 +0000\r\n\
         From: Alice <alice@example.com>\r\n\
         To: Bob <bob@example.net>\r\n\
         Subject: Test message\r\n\
         Date: Mon, 12 Oct 2026 12:00:00 +0000\r\n\
         Message-ID: <1234@example.com>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         {body}"
    )
}

pub(crate) fn options() -> SignerOptions {
    SignerOptions::new("example.com", "sel")
}

pub(crate) fn signing_only(names: &[&str]) -> SignerOptions {
    SignerOptions {
        signed_headers: names.iter().map(|name| (*name).to_owned()).collect(),
        oversigns: false,
        ..options()
    }
}

pub(crate) fn signer_with(options: SignerOptions, key: &SigningKey) -> DkimSigner {
    DkimSigner::new(options, key.clone(), clock()).expect("valid signer options")
}

pub(crate) fn signer() -> DkimSigner {
    signer_with(options(), key())
}

pub(crate) fn signature_field(signer: &DkimSigner, message: &str) -> String {
    let field = signer.sign(message.as_bytes()).expect("a signature");
    String::from_utf8(field).expect("an ASCII signature field")
}

pub(crate) fn sign_with(signer: &DkimSigner, message: &str) -> String {
    signature_field(signer, message) + message
}

pub(crate) fn signed_message() -> String {
    sign_with(&signer(), &message())
}

pub(crate) fn dns_with_record(record: &str) -> Arc<StaticDns> {
    let dns = StaticDns::default();
    dns.txt(KEY_NAME, record);
    Arc::new(dns)
}

pub(crate) fn dns() -> Arc<StaticDns> {
    dns_with_record(&key_record(key()))
}

pub(crate) fn verifier_with(dns: Arc<dyn DnsResolver>, options: VerifierOptions) -> DkimVerifier {
    verifier_at(dns, clock(), options)
}

pub(crate) fn verifier_at(
    dns: Arc<dyn DnsResolver>,
    clock: Arc<dyn Clock>,
    options: VerifierOptions,
) -> DkimVerifier {
    DkimVerifier::new(dns, clock, options)
}

pub(crate) fn verifier() -> DkimVerifier {
    verifier_with(dns(), VerifierOptions::default())
}

pub(crate) async fn verify_one(verifier: &DkimVerifier, message: impl AsRef<[u8]>) -> DkimResult {
    let mut results = verifier.verify(message.as_ref()).await;
    assert_eq!(results.len(), 1, "one signature gives one result");
    results.remove(0)
}

pub(crate) async fn verify(message: impl AsRef<[u8]>) -> DkimResult {
    verify_one(&verifier(), message).await
}

pub(crate) fn replaced(text: &str, find: &str, replacement: &str) -> String {
    assert!(text.contains(find), "'{find}' is not in the text");
    text.replacen(find, replacement, 1)
}

pub(crate) fn insert_before_blank_line(message: &str, header: &str) -> String {
    let (headers, body) = message.split_once("\r\n\r\n").expect("a blank line");
    format!("{headers}\r\n{header}\r\n{body}")
}
