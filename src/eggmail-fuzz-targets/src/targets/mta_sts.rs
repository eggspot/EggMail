use eggmail_tls::MtaStsPolicy;
use eggmail_tls::mta_sts::{MAX_AGE, MAX_MX_PATTERNS, parse_id};

pub(crate) fn run(input: &[u8]) {
    match MtaStsPolicy::parse(input) {
        Ok(policy) => check(&policy),
        Err(error) => assert!(!error.to_string().is_empty(), "a refused policy needs a reason"),
    }

    let text = String::from_utf8_lossy(input);
    if let Ok(policy) = MtaStsPolicy::parse(text.as_bytes()) {
        check(&policy);
    }

    let id = parse_id(&text);
    assert!(id.is_none_or(|id| (1..=32).contains(&id.len())), "an id is 1 to 32 characters");
}

fn check(policy: &MtaStsPolicy) {
    assert!(policy.mx_patterns.len() <= MAX_MX_PATTERNS, "too many MX patterns");
    assert!(policy.max_age <= MAX_AGE, "max_age above the maximum");
    let _ = policy.allows("mx1.example.com");
    let _ = policy.allows("");
    for pattern in &policy.mx_patterns {
        let host = pattern.as_str().replacen('*', "m", 1);
        assert!(policy.allows(&host), "{host} is not allowed by its own pattern");
    }
}
