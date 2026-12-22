use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use eggmail_auth::arc::{
    ArcChainResult, ArcFailure, ArcHeaderKind, ArcSealer, ArcSealerOptions, ArcValidator, ArcValidatorOptions,
    SealOutcome,
};
use eggmail_auth::authentication_results::{AuthenticationResults, MethodResult};
use eggmail_dkim::{SigningKey, dns_record};
use eggmail_testkit::{ManualClock, StaticDns};
use time::OffsetDateTime;
use time::macros::datetime;

pub(crate) const NOW: OffsetDateTime = datetime!(2026-10-12 12:00 UTC);
pub(crate) const SELECTOR: &str = "arc1";
pub(crate) const HOPS: [&str; 6] = ["a.example", "b.example", "c.example", "d.example", "e.example", "f.example"];

static KEYS: LazyLock<Mutex<HashMap<String, SigningKey>>> = LazyLock::new(Mutex::default);

pub(crate) struct SplitMessage {
    pub(crate) fields: Vec<String>,
    pub(crate) body: String,
}

pub(crate) fn key_of(domain: &str) -> SigningKey {
    let mut keys = KEYS.lock().unwrap_or_else(PoisonError::into_inner);
    keys.entry(domain.to_owned()).or_insert_with(|| SigningKey::generate().expect("an RSA key")).clone()
}

pub(crate) fn key_name(domain: &str) -> String {
    dns_record::name(domain, SELECTOR)
}

pub(crate) fn key_record(domain: &str) -> String {
    dns_record::value(&key_of(domain).public_key_base64().expect("a public key"))
}

pub(crate) fn dns_of(domains: &[&str]) -> Arc<StaticDns> {
    let dns = StaticDns::default();
    for domain in domains {
        dns.txt(&key_name(domain), &key_record(domain));
    }

    Arc::new(dns)
}

pub(crate) fn dns_of_all_hops() -> Arc<StaticDns> {
    dns_of(&HOPS)
}

pub(crate) fn original() -> String {
    original_with_body("Hello,\r\n\r\nThis is the body.\r\n")
}

pub(crate) fn original_with_body(body: &str) -> String {
    format!(
        "Received: from client (client.example.org [192.0.2.7])\r\n\tby mx.origin.example with ESMTP id abc123;\r\n\t\
         Mon, 12 Oct 2026 11:59:59 +0000\r\n\
         From: Alice <alice@origin.example>\r\n\
         To: Bob <bob@dest.example>\r\n\
         Subject: Test message\r\n\
         Date: Mon, 12 Oct 2026 12:00:00 +0000\r\n\
         Message-ID: <1234@origin.example>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         \r\n\
         {body}"
    )
}

pub(crate) fn sealer_options(domain: &str) -> ArcSealerOptions {
    ArcSealerOptions::new(domain, SELECTOR)
}

pub(crate) fn sealer_with(options: ArcSealerOptions, key: SigningKey) -> ArcSealer {
    ArcSealer::new(options, key, Arc::new(ManualClock::starting_at(NOW))).expect("valid sealer options")
}

pub(crate) fn sealer(domain: &str) -> ArcSealer {
    sealer_with(sealer_options(domain), key_of(domain))
}

pub(crate) fn results(text: &str) -> AuthenticationResults {
    text.parse().expect("valid authentication results")
}

pub(crate) fn results_of_hop(hop: &str, incoming: &ArcChainResult) -> AuthenticationResults {
    let checks = ["spf=pass smtp.mailfrom=alice@origin.example", "dkim=pass header.d=origin.example"];
    let mut results = AuthenticationResults::new(&format!("mx.{hop}"));
    results.results.extend(checks.map(|check| check.parse::<MethodResult>().expect("a method result")));
    results.results.push(incoming.to_method_result(None));
    results
}

pub(crate) fn sealed_headers(outcome: SealOutcome) -> String {
    match outcome {
        SealOutcome::Sealed { headers, .. } => String::from_utf8(headers).expect("ASCII headers"),
        SealOutcome::NotSealed(reason) => panic!("not sealed: {reason}"),
    }
}

pub(crate) async fn validate_with(message: &str, dns: &Arc<StaticDns>, options: ArcValidatorOptions) -> ArcChainResult {
    ArcValidator::new(dns.clone(), options).validate(message.as_bytes()).await
}

pub(crate) async fn validate(message: &str) -> ArcChainResult {
    validate_with(message, &dns_of_all_hops(), ArcValidatorOptions::default()).await
}

pub(crate) async fn pass_hop(message: &str, sealer: &ArcSealer) -> String {
    pass_changing_hop(message, sealer, str::to_owned).await
}

pub(crate) async fn pass_changing_hop(
    message: &str,
    sealer: &ArcSealer,
    change: impl FnOnce(&str) -> String,
) -> String {
    let incoming = validate(message).await;
    let forwarded = change(message);
    let results = results_of_hop(sealer.domain(), &incoming);
    let outcome = sealer.seal(forwarded.as_bytes(), &results, &incoming).expect("a sealable message");
    sealed_headers(outcome) + &forwarded
}

pub(crate) async fn chain_over(original: String, hop_count: usize) -> String {
    let mut message = original;
    for hop in &HOPS[..hop_count] {
        message = pass_hop(&message, &sealer(hop)).await;
    }

    message
}

pub(crate) async fn chain(hop_count: usize) -> String {
    chain_over(original(), hop_count).await
}

pub(crate) fn replace_first(text: &str, find: &str, replacement: &str) -> String {
    assert!(text.contains(find), "{find:?} not found in\n{text}");
    text.replacen(find, replacement, 1)
}

pub(crate) fn assert_passes(result: &ArcChainResult, message: &str) {
    assert!(result.is_pass(), "{}\n{message}", result.reason);
}

pub(crate) fn assert_fails(result: &ArcChainResult, failure: ArcFailure, instance: Option<usize>) {
    assert_eq!(result.failure, Some(failure), "{}", result.reason);
    if instance.is_some() {
        assert_eq!(result.failed_instance, instance, "{}", result.reason);
    }
}

impl SplitMessage {
    pub(crate) fn of(message: &str) -> Self {
        let (head, body) = message.split_once("\r\n\r\n").unwrap_or((message, ""));
        let mut fields: Vec<String> = Vec::new();
        for line in head.split("\r\n").filter(|line| !line.is_empty()) {
            match fields.last_mut() {
                Some(field) if line.starts_with([' ', '\t']) => field.push_str(&format!("{line}\r\n")),
                _ => fields.push(format!("{line}\r\n")),
            }
        }

        Self { fields, body: body.to_owned() }
    }

    pub(crate) fn joined(&self) -> String {
        format!("{}\r\n{}", self.fields.concat(), self.body)
    }

    pub(crate) fn remove_set(&mut self, instance: usize) {
        self.fields.retain(|field| !(is_arc(field) && is_of_instance(field, instance)));
    }

    pub(crate) fn position(&self, start: &str) -> usize {
        self.fields.iter().position(|field| field.starts_with(start)).expect("a field with this start")
    }
}

pub(crate) fn is_arc(field: &str) -> bool {
    ArcHeaderKind::ALL.iter().any(|kind| {
        field.strip_prefix(kind.name()).is_some_and(|rest| rest.starts_with(':'))
    })
}

fn is_of_instance(field: &str, instance: usize) -> bool {
    field.contains(&format!(": i={instance};"))
}
