use std::sync::Arc;
use std::time::Duration;

use eggmail_core::EmailAddress;
use eggmail_dns::names;
use eggmail_dsn::sender_rewriting::DEFAULT_MAX_AGE_DAYS;
use eggmail_dsn::{BounceTokens, ForwardHopMarker, KeyRing, SenderRewriter};
use eggmail_fuzz_targets::{active_key, retired_key, utf8_or_latin1};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

use super::{add_differences, assert_no_differences, name_of, recorded};

const ACTIVE_KEY: u8 = 0;
const RETIRED_KEY: u8 = 3;
const NOW: OffsetDateTime = datetime!(2026-10-13 12:00 UTC);
const MAX_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);

fn ring_signing_with(key_id: u64) -> Arc<KeyRing> {
    let retired = (RETIRED_KEY, retired_key());
    let ring = if key_id == u64::from(ACTIVE_KEY) {
        KeyRing::new(&[(ACTIVE_KEY, active_key()), retired], ACTIVE_KEY)
    } else {
        KeyRing::new(&[retired], RETIRED_KEY)
    };
    Arc::new(ring.expect("a key ring"))
}

pub(crate) fn bounce_address(input: &[u8]) -> Value {
    let text = utf8_or_latin1(input);
    let (local_part, domain) = text.rsplit_once('@').map_or((&*text, None), |(local, domain)| (local, Some(domain)));
    let tokens = BounceTokens::new(ring_signing_with(u64::from(ACTIVE_KEY)));
    let Some(token) = tokens.decode(local_part, NOW, MAX_AGE) else {
        return json!({ "token": null });
    };
    json!({
        "token": {
            "tenantId": token.tenant_id.to_string(),
            "domainIdPrefix": format!("{:016x}", token.domain_id_prefix),
            "issuedAt": token.issued_at.unix_timestamp(),
            "keyId": token.key_id,
            "destinationTag": token.destination_tag,
        },
        "destination": domain.map(|domain| name_of(tokens.check_destination(&token, domain))),
    })
}

fn assert_same(kind: &str, answer: impl Fn(&Value) -> Value, answer_in: impl Fn(&Value) -> &Value) {
    let recorded = recorded("names-and-tokens");
    let entries = recorded[kind].as_array().expect("a list of answers");
    assert!(!entries.is_empty(), "nothing is recorded for {kind}");
    let mut differences = Vec::new();
    for entry in entries {
        add_differences(&entry.to_string(), answer_in(entry), &answer(entry), &mut differences);
    }

    assert_no_differences(&differences);
}

fn text<'a>(entry: &'a Value, field: &str) -> &'a str {
    entry[field].as_str().expect("a text")
}

fn number(entry: &Value, field: &str) -> u64 {
    entry[field].as_u64().expect("a number")
}

fn moment(entry: &Value, field: &str) -> OffsetDateTime {
    let seconds = i64::try_from(number(entry, field)).expect("a time");
    OffsetDateTime::from_unix_timestamp(seconds).expect("a time")
}

fn id(entry: &Value, field: &str) -> Uuid {
    text(entry, field).parse().expect("an id")
}

#[test]
fn dns_names_are_normalized_as_before() {
    let normalized = |entry: &Value| json!(names::normalize(entry[0].as_str().expect("a name")));
    assert_same("dnsNames", normalized, |entry| &entry[1]);
}

#[test]
fn mail_domains_are_normalized_as_before() {
    let domain = |entry: &Value| {
        let mailbox = format!("a@{}", entry[0].as_str().expect("a name"));
        json!(EmailAddress::parse(&mailbox, true).ok().map(|address| address.domain().to_owned()))
    };
    assert_same("mailDomains", domain, |entry| &entry[1]);
}

#[test]
fn mailboxes_are_accepted_and_written_as_before() {
    for (allows_utf8, field) in [(false, "ascii"), (true, "utf8")] {
        let written = |entry: &Value| {
            json!(EmailAddress::parse(text(entry, "mailbox"), allows_utf8).ok().map(|address| address.to_string()))
        };
        assert_same("mailboxes", written, |entry| &entry[field]);
    }
}

#[test]
fn bounce_addresses_are_written_as_before_and_stay_readable() {
    let local_part = |entry: &Value| {
        let tokens = BounceTokens::new(ring_signing_with(number(entry, "keyId")));
        let (tenant, domain) = (id(entry, "tenant"), id(entry, "domain"));
        let issued_at = moment(entry, "issuedAt");
        let local_part = tokens.local_part(tenant, domain, issued_at, entry["destination"].as_str());
        let read = tokens.decode(&local_part, NOW, MAX_AGE).expect("a token that is still valid");
        assert!(read.tenant_id == tenant && read.is_for_domain(domain) && read.issued_at == issued_at, "{read:?}");
        json!(local_part)
    };
    assert_same("bounceTokens", local_part, |entry| &entry["localPart"]);
}

#[test]
fn rewritten_senders_are_written_as_before() {
    let rewritten = |entry: &Value| {
        let rewriter = SenderRewriter::new(ring_signing_with(number(entry, "keyId")), DEFAULT_MAX_AGE_DAYS)
            .expect("a maximum age that is allowed");
        json!(rewriter.local_part(text(entry, "domain"), text(entry, "localPart"), moment(entry, "at")))
    };
    assert_same("rewrittenSenders", rewritten, |entry| &entry["rewritten"]);
}

#[test]
fn hop_markers_are_written_as_before() {
    let value = |entry: &Value| {
        let marker = ForwardHopMarker::new(ring_signing_with(number(entry, "keyId")));
        let hops = u16::try_from(number(entry, "hops")).expect("a small number");
        json!(marker.value(hops, &ForwardHopMarker::body_hash(text(entry, "body").as_bytes())))
    };
    assert_same("hopMarkers", value, |entry| &entry["value"]);
}
