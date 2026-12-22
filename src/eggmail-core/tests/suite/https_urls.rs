use eggmail_core::HttpsUrl;

#[test]
fn https_urls_are_read_and_written_in_one_form() {
    let cases = [
        ("https://reports.example.com/v1/tlsrpt", "https://reports.example.com/v1/tlsrpt"),
        ("HTTPS://Reports.Example.COM", "https://reports.example.com/"),
        ("https://example.com?a=1", "https://example.com/?a=1"),
        ("https://example.com:443/a", "https://example.com/a"),
        ("https://example.com:8443/a", "https://example.com:8443/a"),
        ("https://münchen.example/a", "https://xn--mnchen-3ya.example/a"),
    ];
    for (text, expected) in cases {
        assert_eq!(HttpsUrl::parse(text).map(|url| url.to_string()).as_deref(), Some(expected), "{text}");
    }

    let url = HttpsUrl::parse("https://example.com:8443/a?b").expect("a URL");
    assert_eq!((url.host(), url.port(), url.path_and_query()), ("example.com", 8443, "/a?b"));
}

#[test]
fn urls_that_are_unsafe_or_not_https_are_refused() {
    let long = format!("https://example.com/{}", "a".repeat(2048));
    let urls = [
        "",
        "https://",
        "https:///x",
        "http://example.com/x",
        "file:///etc/passwd",
        "https://user:pw@example.com/x",
        "https://user@example.com/x",
        "https://localhost/x",
        "https://192.0.2.7/x",
        "https://127.1/x",
        "https://[::1]/x",
        "https://example.com:0/x",
        "https://example.com:65536/x",
        "https://example.com:+1/x",
        "https://example.com/a b",
        "https://example.com/a\r\nHost: evil",
        "https://example.com/a#b",
        "https://example.com\\@evil.example/",
        "https://example.com/ü",
        "https://example\u{FFFD}.com/x",
        &long,
    ];
    for url in urls {
        assert_eq!(HttpsUrl::parse(url), None, "{url}");
    }
}
