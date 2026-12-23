use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use eggmail_auth::spf::{
    MacroContext, MacroKind, MacroString, SpfEvaluator, SpfOptions, SpfRecord, SpfRequest, domain_names,
};
use eggmail_core::SystemClock;

use crate::runtime::wait_for;
use crate::same_everywhere::SameEverywhere;
use crate::text::utf8_or_latin1;

const CLIENT: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 3);
const DOMAIN: &str = "email.example.com";
const SENDER: &str = "strong-bad@email.example.com";
const HELO: &str = "mx.example.org";
const LONGEST_RECORD: usize = 4096;
const LONGEST_NAME: usize = 255;
const LONGEST_EXPLANATION: usize = 512;
const LONGEST_PUBLISHED_TEXT: usize = 4000;
const MOST_LOOKUPS: usize = 11;
const MOST_VOID_LOOKUPS: usize = 3;

pub(crate) fn run(input: &[u8]) {
    let text = utf8_or_latin1(input);
    match SpfRecord::parse(&text, LONGEST_RECORD) {
        Ok(record) => {
            assert!(record.directives.len() <= text.len(), "more directives than characters");
            assert_eq!(SpfRecord::parse(&text, LONGEST_RECORD), Ok(record), "parsing is not deterministic");
        }
        Err(error) => assert!(!error.to_string().is_empty(), "a refused record needs a reason"),
    }

    let context = MacroContext::new(SENDER, DOMAIN, IpAddr::V4(CLIENT), HELO);
    if let Ok(name) = MacroString::parse(&text, MacroKind::DomainSpec) {
        let expanded = name.expand(&context, LONGEST_NAME);
        assert!(expanded.is_none_or(|name| name.len() <= LONGEST_NAME), "an expanded name is too long");
        let _ = name.expand_domain(&context, LONGEST_NAME);
    }

    if let Ok(explanation) = MacroString::parse(&text, MacroKind::Explanation) {
        let expanded = explanation.expand(&context, LONGEST_EXPLANATION);
        assert!(expanded.is_none_or(|text| text.len() <= LONGEST_EXPLANATION), "an explanation is too long");
    }

    let _ = domain_names::normalize_expanded(&text);
    evaluate(&text);
}

fn evaluate(record: &str) {
    let published: String = record.chars().take(LONGEST_PUBLISHED_TEXT).collect();
    let dns = Arc::new(SameEverywhere::with_text(published).and_address(CLIENT));
    let evaluator = SpfEvaluator::new(dns, Arc::new(SystemClock), SpfOptions::default());
    let result = wait_for(evaluator.check(&SpfRequest::for_mail_from(IpAddr::V4(CLIENT), HELO, SENDER)));
    assert!(result.lookup_count <= MOST_LOOKUPS, "{} DNS lookups", result.lookup_count);
    assert!(result.void_lookup_count <= MOST_VOID_LOOKUPS, "{} void lookups", result.void_lookup_count);
}
