use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use eggmail_auth::arc::{ArcFailure, ArcValidator, ArcValidatorOptions};
use eggmail_auth::authentication_results::{AuthenticationResults, MethodResult, read_authserv_id};
use eggmail_auth::dmarc::{DmarcRecord, ReportUri};
use eggmail_auth::reports::{AggregateReport, ReportRecord};
use eggmail_auth::spf::{
    MacroContext, MacroKind, MacroString, SpfEvaluator, SpfOptions, SpfRecord, SpfRequest, domain_names,
};
use eggmail_core::hex;
use eggmail_dkim::{DkimResult, DkimVerifier, KeyRecord, SigningKey, VerifierOptions, dns_record};
use eggmail_fuzz_targets::{SameEverywhere, latin1, utf8_or_latin1, wait_for};
use eggmail_testkit::ManualClock;
use serde_json::{Value, json};
use time::macros::datetime;

use super::name_of;

const BROKEN_KEY: &str = "v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAu4uB";
const LONGEST_KEY_TEXT: usize = 20_000;
const CLIENT: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 3);
const DOMAIN: &str = "email.example.com";
const SENDER: &str = "strong-bad@email.example.com";
const HELO: &str = "mx.example.org";
const LONGEST_RECORD: usize = 4096;
const LONGEST_PUBLISHED_TEXT: usize = 4000;
const LONGEST_NAME: usize = 255;
const LONGEST_EXPLANATION: usize = 512;

static KEY_RECORD: LazyLock<String> = LazyLock::new(|| {
    let path = "../eggmail-auth/tests/fixtures/keys/test-rsa-2048.key";
    let key = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path)).expect("the test key");
    let key = SigningKey::from_pem(&key).and_then(|key| key.public_key_base64()).expect("a usable key");
    dns_record::value(&key)
});

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::starting_at(datetime!(2026-10-12 12:00 UTC)))
}

pub(crate) fn dkim(input: &[u8]) -> Value {
    let dns = Arc::new(SameEverywhere::with_text(KEY_RECORD.as_str()));
    let results = wait_for(DkimVerifier::new(dns, clock(), VerifierOptions::default()).verify(input));
    let text = latin1(&input[..input.len().min(LONGEST_KEY_TEXT)]);
    json!({
        "signatures": results.iter().map(signature).collect::<Vec<_>>(),
        "keyRecord": KeyRecord::parse(&text).ok().as_ref().map(key_record),
        "quotedKeyRecord": dns_record::parse_value(&text).ok().as_ref().map(key_record),
    })
}

fn signature(result: &DkimResult) -> Value {
    json!({
        "status": name_of(result.status),
        "failure": result.failure.map(name_of),
        "domain": result.domain,
        "selector": result.selector,
        "identity": result.identity,
        "algorithm": result.algorithm,
        "keyBits": result.key_bits,
    })
}

fn key_record(record: &KeyRecord) -> Value {
    json!({
        "keyType": record.key_type,
        "publicKey": hex::encode(&record.public_key),
        "hashAlgorithms": record.hash_algorithms,
        "serviceTypes": record.service_types,
        "flags": record.flags,
    })
}

pub(crate) fn headers(input: &[u8]) -> Value {
    let text = utf8_or_latin1(input);
    let dns = Arc::new(SameEverywhere::with_text(BROKEN_KEY));
    let chain = wait_for(ArcValidator::new(dns, ArcValidatorOptions::default()).validate(input));
    let failure = chain.failure.map(|failure| match failure {
        ArcFailure::UnusableKey(failure) => name_of(failure),
        failure => name_of(failure),
    });
    let results = text.parse::<AuthenticationResults>().ok().map(|header| {
        json!({
            "authservId": header.authserv_id,
            "version": header.version,
            "results": header.results.iter().map(method_result).collect::<Vec<_>>(),
        })
    });
    json!({
        "dmarc": DmarcRecord::parse(&text).ok().as_ref().map(dmarc_record),
        "reportUri": ReportUri::parse(&text).as_ref().map(report_uri),
        "methodResult": text.parse::<MethodResult>().ok().as_ref().map(method_result),
        "authservId": read_authserv_id(&text).ok(),
        "results": results,
        "arc": { "status": name_of(chain.status), "failure": failure, "instanceCount": chain.instance_count },
    })
}

fn dmarc_record(record: &DmarcRecord) -> Value {
    json!({
        "policy": name_of(record.policy),
        "subdomainPolicy": record.subdomain_policy.map(name_of),
        "dkimAlignment": name_of(record.dkim_alignment),
        "spfAlignment": name_of(record.spf_alignment),
        "percentage": record.percentage,
        "aggregateReportUris": record.aggregate_report_uris.iter().map(report_uri).collect::<Vec<_>>(),
        "failureReportUris": record.failure_report_uris.iter().map(report_uri).collect::<Vec<_>>(),
        "failureOptions": record.failure_options,
        "failureReportFormat": record.failure_report_format,
        "reportIntervalSeconds": record.report_interval_seconds,
        "isMonitoringFallback": record.is_monitoring_fallback,
    })
}

fn report_uri(uri: &ReportUri) -> Value {
    json!({
        "uri": uri.uri,
        "mailAddress": uri.mail_address.as_ref().map(ToString::to_string),
        "maxSize": uri.max_size,
    })
}

fn method_result(result: &MethodResult) -> Value {
    let properties = result.properties.iter().map(|property| [&property.category, &property.name, &property.value]);
    json!({
        "method": result.method,
        "methodVersion": result.method_version,
        "result": result.result,
        "reason": result.reason,
        "comment": result.comment,
        "properties": properties.collect::<Vec<_>>(),
    })
}

pub(crate) fn aggregate_report(input: &[u8]) -> Value {
    let Ok(report) = AggregateReport::read(input) else {
        return Value::Null;
    };
    let (metadata, policy) = (&report.metadata, &report.published_policy);
    json!({
        "metadata": {
            "organizationName": metadata.organization_name,
            "contactEmail": metadata.contact_email,
            "extraContactInfo": metadata.extra_contact_info,
            "reportId": metadata.report_id,
            "begin": metadata.begin.unix_timestamp(),
            "end": metadata.end.unix_timestamp(),
            "errors": metadata.errors,
        },
        "policy": {
            "domain": policy.domain,
            "dkimAlignment": name_of(policy.dkim_alignment),
            "spfAlignment": name_of(policy.spf_alignment),
            "policy": name_of(policy.policy),
            "subdomainPolicy": name_of(policy.subdomain_policy),
            "percentage": policy.percentage,
            "failureOptions": policy.failure_options,
        },
        "records": report.records.iter().map(report_record).collect::<Vec<_>>(),
    })
}

fn report_record(record: &ReportRecord) -> Value {
    let reasons = record.override_reasons.iter().map(|reason| json!([name_of(reason.kind), reason.comment]));
    let dkim = record
        .dkim_results
        .iter()
        .map(|result| json!([result.domain, result.selector, name_of(result.status), result.human_result]));
    let spf = record
        .spf_results
        .iter()
        .map(|result| json!([result.domain, name_of(result.identity), name_of(result.status)]));
    json!({
        "sourceIp": record.source_ip,
        "count": record.count,
        "headerFrom": record.header_from,
        "envelopeFrom": record.envelope_from,
        "envelopeTo": record.envelope_to,
        "disposition": name_of(record.disposition),
        "dkimAligned": record.is_dkim_aligned,
        "spfAligned": record.is_spf_aligned,
        "reasons": reasons.collect::<Vec<_>>(),
        "dkim": dkim.collect::<Vec<_>>(),
        "spf": spf.collect::<Vec<_>>(),
    })
}

pub(crate) fn spf(input: &[u8]) -> Value {
    let text = utf8_or_latin1(input);
    let context = MacroContext::new(SENDER, DOMAIN, IpAddr::V4(CLIENT), HELO);
    let name = MacroString::parse(&text, MacroKind::DomainSpec).ok().map(|name| {
        json!({
            "expanded": name.expand(&context, LONGEST_NAME),
            "domain": name.expand_domain(&context, LONGEST_NAME),
        })
    });
    let explanation = MacroString::parse(&text, MacroKind::Explanation)
        .ok()
        .map(|explanation| json!({ "expanded": explanation.expand(&context, LONGEST_EXPLANATION) }));
    json!({
        "record": SpfRecord::parse(&text, LONGEST_RECORD).ok().as_ref().map(spf_record),
        "name": name,
        "explanation": explanation,
        "normalizedName": domain_names::normalize_expanded(&text),
        "evaluation": evaluation_of(&text),
    })
}

fn spf_record(record: &SpfRecord) -> Value {
    let directives =
        record.directives.iter().map(|directive| [name_of(directive.status_on_match), directive.text.clone()]);
    let unknown_modifiers = record.unknown_modifiers.iter().map(|modifier| [&modifier.name, &modifier.value]);
    json!({
        "directives": directives.collect::<Vec<_>>(),
        "redirect": record.redirect.as_ref().map(MacroString::source),
        "explanation": record.explanation.as_ref().map(MacroString::source),
        "unknownModifiers": unknown_modifiers.collect::<Vec<_>>(),
    })
}

fn evaluation_of(text: &str) -> Value {
    let published: String = text.chars().take(LONGEST_PUBLISHED_TEXT).collect();
    let dns = Arc::new(SameEverywhere::with_text(published).and_address(CLIENT));
    let request = SpfRequest::for_mail_from(IpAddr::V4(CLIENT), HELO, SENDER);
    let result = wait_for(SpfEvaluator::new(dns, clock(), SpfOptions::default()).check(&request));
    json!({
        "status": name_of(result.status),
        "domain": result.domain,
        "matchedMechanism": result.matched_mechanism,
        "explanation": result.explanation,
        "lookupCount": result.lookup_count,
        "voidLookupCount": result.void_lookup_count,
    })
}
