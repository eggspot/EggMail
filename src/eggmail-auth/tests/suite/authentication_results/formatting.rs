use eggmail_auth::authentication_results::model::format_value;
use eggmail_auth::authentication_results::{AuthenticationResults, InvalidKeyword, MethodResult};
use eggmail_auth::dmarc::{DkimOutcome, DmarcEvaluation, DmarcPolicy, DmarcRecord, DmarcStatus};
use eggmail_auth::spf::{SpfIdentity, SpfStatus};

const SERVER: &str = "mx.example.org";

fn body_of(results: impl IntoIterator<Item = MethodResult>) -> String {
    AuthenticationResults { results: results.into_iter().collect(), ..AuthenticationResults::new(SERVER) }
        .to_field_body()
}

fn result(method: &str, result: &str) -> MethodResult {
    MethodResult::new(method, result).expect("valid keywords")
}

fn dkim(domain: &str, has_passed: bool, selector: Option<&str>) -> MethodResult {
    let selector = selector.map(str::to_owned);
    MethodResult::for_dkim(&DkimOutcome { domain: domain.to_owned(), selector, has_passed })
}

#[test]
fn without_results_the_field_says_none() {
    assert_eq!(AuthenticationResults::new(SERVER).to_field_body(), "mx.example.org; none");
    let versioned = AuthenticationResults { version: Some(1), ..AuthenticationResults::new(SERVER) };
    assert_eq!(versioned.to_field_body(), "mx.example.org 1; none");
}

#[test]
fn spf_results_name_the_identity_that_was_checked() {
    let mail_from = MethodResult::for_spf(SpfStatus::Pass, SpfIdentity::MailFrom, "user@example.com");
    assert_eq!(body_of([mail_from]), "mx.example.org;\r\n\tspf=pass smtp.mailfrom=user@example.com");

    let helo = MethodResult::for_spf(SpfStatus::SoftFail, SpfIdentity::Helo, "helo.example.net")
        .with_comment("best guess record for domain");
    assert_eq!(
        body_of([helo]),
        "mx.example.org;\r\n\tspf=softfail (best guess record for domain) smtp.helo=helo.example.net"
    );
}

#[test]
fn every_spf_status_has_its_keyword() {
    for status in SpfStatus::ALL {
        let result = MethodResult::for_spf(status, SpfIdentity::MailFrom, "example.com");
        assert_eq!(result.to_string(), format!("spf={} smtp.mailfrom=example.com", status.name()));
    }
}

#[test]
fn dkim_results_come_from_an_outcome_or_from_the_text_of_a_verifier() {
    let verified = "dkim=pass header.d=third.org header.s=s3 header.b=AbCdEfGh".parse().expect("a valid clause");
    let results = [
        dkim("example.com", true, Some("sel1")),
        dkim("other.net", false, None).with_comment("body hash did not verify"),
        verified,
    ];
    assert_eq!(
        body_of(results),
        "mx.example.org;\r\n\t\
         dkim=pass header.d=example.com header.s=sel1;\r\n\t\
         dkim=fail (body hash did not verify) header.d=other.net;\r\n\t\
         dkim=pass header.d=third.org header.s=s3 header.b=AbCdEfGh"
    );
}

#[test]
fn dmarc_results_show_the_policy_and_the_disposition() {
    let without_policy = DmarcEvaluation::without_policy(DmarcStatus::None, "example.com", "no DMARC record");
    let without_policy_body = body_of([MethodResult::for_dmarc(&without_policy)]);
    assert_eq!(without_policy_body, "mx.example.org;\r\n\tdmarc=none header.from=example.com");

    let record = DmarcRecord::parse("v=DMARC1; p=reject; sp=quarantine").expect("a valid record");
    let rejected = DmarcEvaluation {
        status: DmarcStatus::Fail,
        disposition: DmarcPolicy::Reject,
        record: Some(record),
        ..without_policy
    };
    assert_eq!(
        body_of([MethodResult::for_dmarc(&rejected)]),
        "mx.example.org;\r\n\tdmarc=fail (p=REJECT sp=QUARANTINE dis=REJECT) header.from=example.com"
    );
}

#[test]
fn clauses_keep_their_order() {
    let dmarc = result("dmarc", "pass").with_property("header", "from", "example.com").expect("valid keywords");
    let results = [
        MethodResult::for_spf(SpfStatus::Pass, SpfIdentity::MailFrom, "bounce@example.com"),
        dkim("example.com", true, Some("s1")),
        result("arc", "none"),
        dmarc,
    ];
    assert_eq!(
        body_of(results),
        "mx.example.org;\r\n\t\
         spf=pass smtp.mailfrom=bounce@example.com;\r\n\t\
         dkim=pass header.d=example.com header.s=s1;\r\n\t\
         arc=none;\r\n\t\
         dmarc=pass header.from=example.com"
    );
}

#[test]
fn values_are_quoted_when_they_are_not_a_token_an_address_or_a_domain() {
    let cases = [
        ("example.com", "example.com"),
        ("user@example.com", "user@example.com"),
        ("first.last+tag@example.com", "first.last+tag@example.com"),
        ("@example.com", "@example.com"),
        ("abc123", "abc123"),
        ("a b", r#""a b""#),
        (r#"a"b"#, r#""a\"b""#),
        (r"a\b", r#""a\\b""#),
        ("a;b", r#""a;b""#),
        ("a(b)", r#""a(b)""#),
        ("2001:db8::1", r#""2001:db8::1""#),
        ("a=b", r#""a=b""#),
        ("a/b", r#""a/b""#),
        ("", r#""""#),
        ("user name@example.com", r#""user name@example.com""#),
        (r#""quoted"@example.com"#, r#""\"quoted\"@example.com""#),
        ("a@b@example.com", r#""a@b@example.com""#),
        ("b\u{fc}cher.example", r#""b?cher.example""#),
    ];
    for (value, expected) in cases {
        assert_eq!(format_value(value), expected, "{value:?}");
    }
}

#[test]
fn control_characters_cannot_add_lines_or_headers() {
    let hostile = result("dkim", "pass")
        .with_property("header", "d", "evil.com\r\nX-Injected: yes")
        .and_then(|result| result.with_property("header", "s", "a\nb"))
        .expect("valid keywords")
        .with_comment("x)\r\nBcc: boss@example.com")
        .with_reason("r\r\nr");
    let body = body_of([hostile]);
    assert!(body.split("\r\n").skip(1).all(|line| line.starts_with('\t')), "{body:?}");
    assert!(!body.replace("\r\n\t", "").contains(['\r', '\n']), "{body:?}");
    let parsed: AuthenticationResults = body.parse().expect("a valid field body");
    assert_eq!(parsed.results.len(), 1);
    assert_eq!(parsed.results[0].property("header", "d"), Some("evil.com  X-Injected: yes"));
}

#[test]
fn comments_escape_parentheses_and_backslashes() {
    let body = body_of([result("spf", "pass").with_comment(r"a (nested) \ comment")]);
    assert_eq!(body, "mx.example.org;\r\n\tspf=pass (a \\(nested\\) \\\\ comment)");
    let parsed: AuthenticationResults = body.parse().expect("a valid field body");
    assert_eq!(parsed.results[0].comment.as_deref(), Some(r"a (nested) \ comment"));
}

#[test]
fn reasons_and_method_versions_are_written() {
    let failed = dkim("example.com", false, None).with_reason("bad signature");
    assert_eq!(body_of([failed]), "mx.example.org;\r\n\tdkim=fail reason=\"bad signature\" header.d=example.com");
    let mut versioned = result("dkim", "pass");
    versioned.method_version = Some(1);
    assert_eq!(body_of([versioned]), "mx.example.org;\r\n\tdkim/1=pass");
}

#[test]
fn a_server_id_that_is_not_a_token_is_quoted() {
    assert_eq!(AuthenticationResults::new("mx host").to_field_body(), "\"mx host\"; none");
}

#[test]
fn long_clauses_are_folded_at_78_columns() {
    let mut long = result("dkim", "pass").with_comment(
        "this is a long comment that explains in some detail why the signature was accepted by this particular verifier",
    );
    let properties = [
        ("header", "d", "example.com"),
        ("header", "s", "selector-one"),
        ("header", "i", "@mail.example.com"),
        ("header", "a", "rsa-sha256"),
        ("header", "b", "AbCdEfGhIjKl"),
        ("policy", "note", "a long note that needs to be quoted"),
    ];
    for (category, name, value) in properties {
        long = long.with_property(category, name, value).expect("valid keywords");
    }

    let body = body_of([long]);
    assert!(body.split("\r\n").all(|line| line.len() <= 78), "{body}");
    assert!(body.split("\r\n").count() > 2, "{body}");
    let parsed: AuthenticationResults = body.parse().expect("a valid field body");
    assert_eq!(parsed.results[0].properties.len(), 6);
    assert_eq!(parsed.results[0].property("policy", "note"), Some("a long note that needs to be quoted"));
    assert!(parsed.results[0].comment.as_ref().is_some_and(|comment| comment.starts_with("this is a long comment")));
}

#[test]
fn invalid_keywords_are_rejected() {
    for (method, outcome, invalid) in [
        ("", "pass", ""),
        ("spf", "", ""),
        ("sp f", "pass", "sp f"),
        ("spf", "pa;ss", "pa;ss"),
        ("-spf", "pass", "-spf"),
    ] {
        assert_eq!(MethodResult::new(method, outcome), Err(InvalidKeyword(invalid.to_owned())));
    }

    for (category, name, invalid) in [("smtp", "mail from", "mail from"), ("smtp.x", "mailfrom", "smtp.x")] {
        let rejected = result("spf", "pass").with_property(category, name, "x");
        assert_eq!(rejected, Err(InvalidKeyword(invalid.to_owned())));
    }
}
