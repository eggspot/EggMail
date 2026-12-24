use std::sync::Arc;

use eggmail_auth::arc::{ArcChainResult, ArcValidatorOptions};
use eggmail_dkim::dns_record;
use eggmail_testkit::StaticDns;
use serde_json::Value;

use super::support::{HOPS, key_name, results_of_hop, sealed_headers, sealer_options, sealer_with, validate_with};
use crate::fixtures::test_key;

fn fixtures(kind: &str) -> Vec<Value> {
    let fixtures: Value =
        serde_json::from_str(include_str!("../../fixtures/mimekit.json")).expect("the chains judged by MimeKit");
    let cases = fixtures[kind].as_array().expect("a list of cases").clone();
    assert!(cases.len() >= HOPS.len(), "only {} {kind}", cases.len());
    cases
}

fn text<'a>(case: &'a Value, field: &str) -> &'a str {
    case[field].as_str().expect("a text")
}

async fn validate(message: &str) -> ArcChainResult {
    let record = dns_record::value(&test_key().public_key_base64().expect("a public key"));
    let dns = StaticDns::default();
    for hop in HOPS {
        dns.txt(&key_name(hop), &record);
    }

    validate_with(message, &Arc::new(dns), ArcValidatorOptions::default()).await
}

#[tokio::test]
async fn chains_get_the_verdict_mimekit_gave_them() {
    for case in fixtures("chains") {
        let chain = validate(text(&case, "message")).await;
        let name = text(&case, "name");
        assert_eq!(format!("{:?}", chain.status), text(&case, "status"), "{name}: {}", chain.reason);
        let failure = chain.failure.map(|failure| format!("{failure:?}"));
        assert_eq!(failure.as_deref(), case["failure"].as_str(), "{name}: {}", chain.reason);
        assert_eq!(serde_json::json!(chain.instance_count), case["instanceCount"], "{name}");
        assert_eq!(serde_json::json!(chain.seal_domains), case["sealDomains"], "{name}");
    }
}

#[tokio::test]
async fn our_sets_are_the_ones_mimekit_accepted() {
    for case in fixtures("acceptedByMimeKit") {
        let (hop, message) = (text(&case, "hop"), text(&case, "message"));
        let incoming = validate(message).await;
        let sealer = sealer_with(sealer_options(hop), test_key());
        let outcome = sealer.seal(message.as_bytes(), &results_of_hop(hop, &incoming), &incoming);
        assert_eq!(sealed_headers(outcome.expect("a sealable message")), text(&case, "headers"), "{hop}\n{message}");
    }
}
