use eggmail_auth::authentication_results::{select_trusted, should_remove_on_ingress};

const OWN_IDS: [&str; 2] = ["mx.example.org", "other-id.example.org"];

#[test]
fn fields_that_claim_to_be_ours_or_cannot_be_read_are_removed() {
    let cases = [
        ("mx.example.org; spf=pass", true),
        ("MX.Example.ORG.; spf=pass", true),
        ("\"mx.example.org\"; spf=pass", true),
        ("other-id.example.org; none", true),
        ("other.net; spf=pass", false),
        ("mx.example.org.evil.net; spf=pass", false),
        ("garbage", false),
        ("", true),
    ];
    for (body, expected) in cases {
        assert_eq!(should_remove_on_ingress(body, &OWN_IDS), expected, "{body:?}");
    }
}

#[test]
fn only_readable_fields_of_trusted_servers_are_selected() {
    let bodies = [
        "mx.example.org; spf=pass smtp.mailfrom=a@example.com",
        "evil.net; dkim=pass header.d=bank.com",
        "mx.example.org; broken",
        "MX.example.org; dkim=pass header.d=example.com",
    ];
    let trusted = select_trusted(bodies, &["mx.example.org"]);
    let methods: Vec<&str> = trusted.iter().map(|results| results.results[0].method.as_str()).collect();
    assert_eq!(methods, ["spf", "dkim"]);
    assert!(select_trusted(bodies, &[] as &[&str]).is_empty());
}
