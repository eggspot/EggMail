use eggmail_auth::authentication_results::parser::MAX_LENGTH;
use eggmail_auth::authentication_results::{AuthenticationResults, MethodResult};

fn parse(body: &str) -> AuthenticationResults {
    body.parse().unwrap_or_else(|error| panic!("{body:?}: {error}"))
}

fn is_rejected(body: &str) -> bool {
    body.parse::<AuthenticationResults>().is_err()
}

#[test]
fn a_field_can_say_that_nothing_was_checked() {
    let parsed = parse("example.org 1; none");
    assert_eq!((parsed.authserv_id.as_str(), parsed.version), ("example.org", Some(1)));
    assert!(parsed.results.is_empty());
    assert!(parse("example.org; NONE (no checks)").results.is_empty());
}

#[test]
fn rfc_8601_several_dkim_results_with_reasons() {
    let parsed = parse(
        "example.com;\r\n\tdkim=pass reason=\"good signature\"\r\n\t  header.i=@mail-router.example.net;\r\n\t\
         dkim=fail reason=\"bad signature\"\r\n\t  header.i=@newyork.example.com",
    );
    assert_eq!(parsed.version, None);
    let [passed, failed] = parsed.results.as_slice() else {
        panic!("{parsed:?}");
    };
    assert_eq!((passed.result.as_str(), passed.reason.as_deref()), ("pass", Some("good signature")));
    assert_eq!(passed.property("header", "i"), Some("@mail-router.example.net"));
    assert_eq!((failed.result.as_str(), failed.reason.as_deref()), ("fail", Some("bad signature")));
}

#[test]
fn rfc_8601_authentication_and_spf() {
    let parsed = parse(
        "example.com;\r\n\tauth=pass (cram-md5) smtp.auth=sender@example.com;\r\n\t\
         spf=fail smtp.mailfrom=example.com",
    );
    let auth = &parsed.results[0];
    assert_eq!((auth.method.as_str(), auth.comment.as_deref()), ("auth", Some("cram-md5")));
    assert_eq!(auth.property("smtp", "auth"), Some("sender@example.com"));
    assert_eq!(parsed.results[1].result, "fail");
}

#[test]
fn a_field_of_a_large_provider_is_read() {
    let parsed = parse(
        "mx.google.com; spf=pass (google.com: domain of sender@example.com designates 192.0.2.1 as permitted \
         sender) smtp.mailfrom=sender@example.com; dkim=pass header.i=@example.com header.s=s1 \
         header.b=abcDEF12; dmarc=pass (p=NONE sp=NONE dis=NONE) header.from=example.com",
    );
    let comment = "google.com: domain of sender@example.com designates 192.0.2.1 as permitted sender";
    assert_eq!(parsed.results.len(), 3);
    assert_eq!(parsed.results[0].comment.as_deref(), Some(comment));
    assert_eq!(parsed.results[0].property("smtp", "mailfrom"), Some("sender@example.com"));
    assert_eq!(parsed.results[1].property("header", "b"), Some("abcDEF12"));
    assert_eq!(parsed.results[2].comment.as_deref(), Some("p=NONE sp=NONE dis=NONE"));
}

#[test]
fn keywords_are_read_in_any_case_and_methods_can_have_a_version() {
    let parsed = parse("Example.COM; DKIM/1=Pass Header.D=example.com");
    let dkim = &parsed.results[0];
    assert_eq!((dkim.method.as_str(), dkim.method_version, dkim.result.as_str()), ("dkim", Some(1), "pass"));
    assert_eq!(dkim.property("HEADER", "D"), Some("example.com"));
    assert_eq!(parsed.authserv_id, "Example.COM");
}

#[test]
fn quoted_values_can_contain_anything() {
    let parsed = parse(r#"example.com; dkim=pass header.d="a \"quoted\" \\ value; with semicolon""#);
    assert_eq!(parsed.results[0].property("header", "d"), Some(r#"a "quoted" \ value; with semicolon"#));
}

#[test]
fn comments_can_stand_between_all_parts() {
    let parsed = parse(
        "(lead) example.com (id) ; (before) spf (m) = (r) pass (outer (inner) text) \
         smtp (p) . (q) mailfrom (e) = (v) example.com (tail)",
    );
    let spf = &parsed.results[0];
    assert_eq!((parsed.authserv_id.as_str(), spf.result.as_str()), ("example.com", "pass"));
    assert_eq!(spf.comment.as_deref(), Some("outer (inner) text"));
    assert_eq!(spf.property("smtp", "mailfrom"), Some("example.com"));
}

#[test]
fn small_deviations_are_tolerated() {
    let unquoted = parse("example.com; iprev=pass policy.iprev=2001:db8::1");
    assert_eq!(unquoted.results[0].property("policy", "iprev"), Some("2001:db8::1"));
    assert!(parse("example.com; arc=none").results[0].properties.is_empty());
    assert_eq!(parse("example.com; spf=pass;").results.len(), 1);
}

#[test]
fn results_can_be_selected_by_method() {
    let parsed = parse("example.com; dkim=pass header.d=a.com; dkim=fail header.d=b.com; spf=pass");
    assert_eq!((parsed.for_method("DKIM").count(), parsed.for_method("spf").count()), (2, 1));
}

#[test]
fn malformed_fields_are_rejected() {
    let malformed = [
        "",
        "   ",
        ";",
        "example.com",
        "example.com;",
        "example.com; spf",
        "example.com; spf=",
        "example.com; =pass",
        "example.com; spf=pass smtp",
        "example.com; spf=pass smtp.mailfrom",
        "example.com; spf=pass smtp.mailfrom=",
        "example.com; spf=pass smtp.=x",
        "example.com; spf=pass (unterminated",
        "example.com; spf=pass x.y=\"unterminated",
        "example.com; spf=pass stray",
        "example.com; spf=pass nonreason=x",
        "example.com; spf=pass )",
        "example.com; spf=pass none",
        "example.com; none extra",
        "example.com 99999; spf=pass",
        "example.com 1 2; spf=pass",
        "\"unterminated; spf=pass",
    ];
    for body in malformed {
        assert!(is_rejected(body), "{body:?}");
    }
}

#[test]
fn hostile_fields_are_bounded() {
    let too_long = format!("example.com; spf=pass {}", "x".repeat(MAX_LENGTH));
    let nested = format!("example.com; spf=pass {}x{}", "(".repeat(5000), ")".repeat(5000));
    let many_clauses = format!("example.com{}", "; spf=pass".repeat(1000));
    assert!(is_rejected(&too_long) && is_rejected(&nested) && is_rejected(&many_clauses));
}

#[test]
fn a_single_clause_is_read_and_normalized() {
    let clause: MethodResult = "  DKIM=Pass   header.d=Example.com  ".parse().expect("a valid clause");
    assert_eq!(clause.to_string(), "dkim=pass header.d=Example.com");
}

#[test]
fn a_single_clause_cannot_smuggle_in_more() {
    let clauses = [
        "",
        "nope",
        "garbage",
        "dkim=pass; spf=pass",
        "dkim=pass\r\nX-Evil: 1",
        "dkim=pass header.d=x.com;\r\n\tspf=pass",
    ];
    for clause in clauses {
        assert!(clause.parse::<MethodResult>().is_err(), "{clause:?}");
    }
}
