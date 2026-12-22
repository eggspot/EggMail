use eggmail_auth::arc::{
    ArcChainResult, ArcChainStatus, ArcFailure, ArcMessageSignature, ArcResults, ArcSeal,
};
use eggmail_auth::authentication_results::AuthenticationResults;
use eggmail_dkim::Canonicalization;

const SIGNATURE: &str = "QUJDREVGR0g=";

#[test]
fn valid_seals_are_read() {
    let cases = [
        ("i=1; a=rsa-sha256; cv=none; d=Example.COM; s=sel; t=1700000000; b=QUJDREVGR0g=", 1, ArcChainStatus::None),
        (
            "  i=50 ;a=rsa-sha256;\r\n\tcv=PASS;d=example.com;s=sel;b=QUJD\r\n REVGR0g=  ;",
            50,
            ArcChainStatus::Pass,
        ),
        (
            "i=2; a=RSA-SHA256; cv=fail; d=example.com.; s=sel; x_unknown=whatever; b=QUJDREVGR0g=",
            2,
            ArcChainStatus::Fail,
        ),
    ];
    for (value, instance, chain_status) in cases {
        let seal = ArcSeal::parse_value(value).unwrap_or_else(|error| panic!("{value}: {error}"));

        assert_eq!(seal.signing.instance, instance);
        assert_eq!(seal.chain_status, chain_status);
        assert_eq!(seal.signing.domain, "example.com");
        assert_eq!(seal.signing.algorithm, "rsa-sha256");
        assert_eq!(seal.signing.signature, b"ABCDEFGH");
    }
}

#[test]
fn invalid_seals_are_refused() {
    let tags = [
        "",
        "a=rsa-sha256; cv=none; d=example.com; s=sel; b=SIG",
        "i=0; a=rsa-sha256; cv=none; d=example.com; s=sel; b=SIG",
        "i=01; a=rsa-sha256; cv=none; d=example.com; s=sel; b=SIG",
        "i=51; a=rsa-sha256; cv=none; d=example.com; s=sel; b=SIG",
        "i=1x; a=rsa-sha256; cv=none; d=example.com; s=sel; b=SIG",
        "i=1; cv=none; d=example.com; s=sel; b=SIG",
        "i=1; a=rsa-sha256; d=example.com; s=sel; b=SIG",
        "i=1; a=rsa-sha256; cv=unknown; d=example.com; s=sel; b=SIG",
        "i=1; a=rsa-sha256; cv=none; s=sel; b=SIG",
        "i=1; a=rsa-sha256; cv=none; d=example; s=sel; b=SIG",
        "i=1; a=rsa-sha256; cv=none; d=exämple.com; s=sel; b=SIG",
        "i=1; a=rsa-sha256; cv=none; d=example.com; b=SIG",
        "i=1; a=rsa-sha256; cv=none; d=example.com; s=sel",
        "i=1; a=rsa-sha256; cv=none; d=example.com; s=sel; b=",
        "i=1; a=rsa-sha256; cv=none; d=example.com; s=sel; b=***",
        "i=1; a=rsa-sha256; cv=none; d=example.com; s=sel; t=abc; b=SIG",
        "i=1; a=rsa-sha256; cv=none; cv=pass; d=example.com; s=sel; b=SIG",
        "i=1; a=rsa-sha256; cv=none; d=example.com; s=sel; h=from; b=SIG",
        "i=1;; a=rsa-sha256; cv=none; d=example.com; s=sel; b=SIG",
        ";i=1; a=rsa-sha256; cv=none; d=example.com; s=sel; b=SIG",
        "i=1; a=rsa-sha256; cv none; d=example.com; s=sel; b=SIG",
    ];
    for value in tags {
        let error = ArcSeal::parse_value(&value.replace("SIG", SIGNATURE)).expect_err(value);

        assert!(!error.to_string().is_empty(), "{value}");
    }
}

#[test]
fn an_instance_above_fifty_is_too_many_instances() {
    let value = format!("i=51; a=rsa-sha256; cv=none; d=example.com; s=sel; b={SIGNATURE}");

    let error = ArcSeal::parse_value(&value).expect_err("instance 51");

    assert_eq!(error.failure, ArcFailure::TooManyInstances);
}

#[test]
fn message_signatures_give_their_canonicalizations_and_header_names() {
    let (simple, relaxed) = (Canonicalization::Simple, Canonicalization::Relaxed);
    let cases = [("c=relaxed/simple;", relaxed, simple), ("", simple, simple), ("c=relaxed;", relaxed, simple)];
    for (tag, header, body) in cases {
        let value = format!(
            "i=3; a=rsa-sha256; {tag} d=example.com; s=sel; h=From : To:Subject:from; bh={SIGNATURE}; b={SIGNATURE}"
        );
        let signature = ArcMessageSignature::parse_value(&value).expect("a valid message signature");

        assert_eq!(signature.signing.instance, 3);
        assert_eq!(signature.signed_headers, ["from", "to", "subject", "from"]);
        assert_eq!((signature.header_canonicalization, signature.body_canonicalization), (header, body), "{tag}");
    }
}

#[test]
fn invalid_message_signatures_are_refused() {
    let tags = [
        "bh=SIG; b=SIG",
        "h=from; b=SIG",
        "h=from; bh=SIG",
        "c=weird/relaxed; h=from; bh=SIG; b=SIG",
        "h=from::to; bh=SIG; b=SIG",
        "h=from:ARC-Seal; bh=SIG; b=SIG",
        "h=arc-message-signature; bh=SIG; b=SIG",
        "l=10; h=from; bh=SIG; b=SIG",
        "h=fr om; bh=SIG; b=SIG",
    ];
    for tail in tags {
        let value = format!("i=1; a=rsa-sha256; d=example.com; s=sel; {}", tail.replace("SIG", SIGNATURE));

        assert!(ArcMessageSignature::parse_value(&value).is_err(), "{value}");
    }
}

#[test]
fn valid_results_are_read() {
    let cases = [
        ("i=1; mx.example.com; spf=pass smtp.mailfrom=a@b.example", 1),
        (" i = 7 ;\r\n\tmx.example.com;\r\n\tdkim=pass header.d=b.example", 7),
        ("i=50; mx.example.com; none", 50),
    ];
    for (value, instance) in cases {
        let header = ArcResults::parse_value(value).unwrap_or_else(|error| panic!("{value}: {error}"));

        assert_eq!(header.instance, instance);
        assert_eq!(header.results.expect("readable results").authserv_id, "mx.example.com");
        assert!(!header.body.contains(['\r', '\n']));
    }
}

#[test]
fn invalid_results_are_refused() {
    let values = [
        "",
        "mx.example.com; none",
        "i=; mx.example.com; none",
        "i=1 mx.example.com",
        "i=1;",
        "i=1;   \r\n ",
        "i=0; mx.example.com; none",
        "i=51; mx.example.com; none",
        "i=1; mx.example.com;\u{1} none",
    ];
    for value in values {
        assert!(ArcResults::parse_value(value).is_err(), "{value:?}");
    }
}

#[test]
fn a_results_body_outside_rfc_8601_is_kept_without_parsed_results() {
    let header = ArcResults::parse_value("i=1; this is ;; not (( valid").expect("a readable instance");

    assert_eq!(header.body, "this is ;; not (( valid");
    assert_eq!(header.results, None);
}

#[test]
fn a_chain_result_is_written_as_an_arc_method_result() {
    let pass = ArcChainResult {
        status: ArcChainStatus::Pass,
        oldest_passing_instance: Some(2),
        ..ArcChainResult::default()
    };
    let bare_pass = ArcChainResult { status: ArcChainStatus::Pass, ..ArcChainResult::default() };
    let fail = ArcChainResult::failed(ArcFailure::SealMismatch, "ARC-Seal did not verify");
    let cases = [
        (&pass, None, "arc=pass header.oldest-pass=2"),
        (&pass, Some("192.0.2.1"), "arc=pass header.oldest-pass=2 smtp.remote-ip=192.0.2.1"),
        (&pass, Some("::ffff:192.0.2.1"), "arc=pass header.oldest-pass=2 smtp.remote-ip=192.0.2.1"),
        (&pass, Some("2001:db8::1"), "arc=pass header.oldest-pass=2 smtp.remote-ip=\"2001:db8::1\""),
        (&bare_pass, None, "arc=pass"),
        (&ArcChainResult::without_sets(), None, "arc=none"),
        (&fail, None, "arc=fail reason=\"ARC-Seal did not verify\""),
    ];
    for (result, remote_ip, expected) in cases {
        let method_result = result.to_method_result(remote_ip.map(|ip: &str| ip.parse().expect("an IP address")));
        let mut results = AuthenticationResults::new("mx.example.com");
        results.results.push(method_result.clone());

        assert_eq!(method_result.to_string(), expected);
        assert_eq!(results.to_field_body().parse(), Ok(results));
    }
}
