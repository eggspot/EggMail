use eggmail_core::IpNetwork;
use eggmail_webhooks::{WebhookUrlError, WebhookUrlRules};

const HTTPS_ONLY: WebhookUrlRules<'static> = WebhookUrlRules { allow_http: false, allowed_networks: &[] };

fn network(text: &str) -> IpNetwork {
    text.parse().expect("a network")
}

#[test]
fn a_url_aimed_at_an_internal_service_or_with_a_forbidden_form_is_refused() {
    let refused = [
        "https://2130706433/",
        "https://0x7f000001/",
        "https://0x7f.0x0.0x0.0x1/",
        "https://0177.0.0.1/",
        "https://017700000001/",
        "https://127.1/",
        "https://127.0.1/",
        "https://2852039166/latest/meta-data/",
        "https://0xa9fea9fe/latest/meta-data/",
        "https://0251.0376.0251.0376/",
        "https://169.254.169.254:80/latest/meta-data/",
        "https://169.254.169.254./latest/",
        "https://127.0.0.1./",
        "https://127.0.0.1/",
        "https://0/",
        "https://0.0.0.0/",
        "https://[::1]/",
        "https://[::]/",
        "https://[0:0:0:0:0:0:0:1]/",
        "https://[::ffff:127.0.0.1]/",
        "https://[::ffff:7f00:1]/",
        "https://[0:0:0:0:0:ffff:7f00:1]/",
        "https://[::ffff:169.254.169.254]/",
        "https://[::127.0.0.1]/",
        "https://[64:ff9b::7f00:1]/",
        "https://[64:ff9b::a9fe:a9fe]/",
        "https://[2002:7f00:1::]/",
        "https://[2002:a9fe:a9fe::]/",
        "https://[fd00:ec2::254]/latest/meta-data/",
        "https://[fe80::1]/",
        "https://[fe80::1%25eth0]/",
        "https://[fec0::1]/",
        "https://[2001::1]/",
        "https://10.0.0.1/",
        "https://172.16.0.1:8443/",
        "https://192.168.0.1/",
        "https://100.100.100.200/",
        "https://localhost/",
        "https://LOCALHOST/",
        "https://localhost./",
        "https://app.localhost/",
        "http://localhost:8080/",
        "https://user:pw@hooks.example.com/",
        "https://hooks.example.com@127.0.0.1/",
        "https://hooks.example.com:443@127.0.0.1/",
        "https://user@hooks.example.com/",
        "https://@hooks.example.com/",
        "https://hooks.example.com\\@127.0.0.1/",
        "file:///etc/passwd",
        "gopher://hooks.example.com/_GET%20/",
        "ftp://hooks.example.com/",
        "ws://hooks.example.com/",
        "wss://hooks.example.com/",
        "javascript:alert(1)",
        "data:text/plain,hi",
        "//hooks.example.com/",
        "hooks.example.com/path",
        "http://hooks.example.com/",
        "https://127.0.0.1#@hooks.example.com/",
        "https://127.0.0.1?@hooks.example.com/",
        "https://127.0.0.1/@hooks.example.com/",
        "https://127.0.0.1:443/hooks.example.com",
        "https://",
        "not a url",
        " ",
        "",
    ];
    for text in refused {
        assert!(HTTPS_ONLY.check(text).is_err(), "{text}");
    }
}

#[test]
fn a_public_host_is_accepted_and_is_the_host_that_will_be_called() {
    let accepted = [
        ("https://hooks.example.com/path", "hooks.example.com"),
        ("https://hooks.example.com:8443/path?x=1", "hooks.example.com"),
        ("https://hooks.example.com:25/", "hooks.example.com"),
        ("https://8.8.8.8/", "8.8.8.8"),
        ("https://[2606:4700:4700::1111]/", "[2606:4700:4700::1111]"),
        ("https://hooks.example.com/a%20b", "hooks.example.com"),
        ("https://hooks.example.com/%E2%80%AE", "hooks.example.com"),
        ("https://hooks.example.com/\u{30d5}\u{30c3}\u{30af}", "hooks.example.com"),
        ("https://hooks.example.com/@someone", "hooks.example.com"),
        ("https://\u{4f8b}\u{3048}.jp/hook", "xn--r8jz45g.jp"),
        ("  https://hooks.example.com/x  ", "hooks.example.com"),
    ];
    for (text, host) in accepted {
        let url = HTTPS_ONLY.check(text).unwrap_or_else(|error| panic!("{text}: {error}"));
        assert_eq!(url.host_str(), Some(host), "{text}");
    }
}

#[test]
fn a_space_a_control_character_or_a_text_direction_control_inside_is_refused() {
    let characters = [
        ' ', '\t', '\r', '\n', '\0', '\\', '\u{85}', '\u{a0}', '\u{2028}', '\u{2029}', '\u{202a}', '\u{202b}',
        '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ];
    for character in characters {
        let refused = HTTPS_ONLY.check(&format!("https://hooks.example.com/a{character}b"));
        assert_eq!(refused.err(), Some(WebhookUrlError::ForbiddenCharacter), "{character:?}");
    }

    assert!(WebhookUrlError::ForbiddenCharacter.to_string().contains("must not contain"));
}

#[test]
fn a_url_may_be_as_long_as_the_limit() {
    let start = "https://hooks.example.com/";
    let longest = format!("{start}{}", "x".repeat(2048 - start.len()));
    assert!(HTTPS_ONLY.check(&longest).is_ok());
    assert_eq!(HTTPS_ONLY.check(&format!("{longest}x")).err(), Some(WebhookUrlError::NotAbsolute));
}

#[test]
fn http_is_accepted_when_the_operator_allows_it() {
    let rules = WebhookUrlRules { allow_http: true, allowed_networks: &[] };
    assert!(rules.check("http://hooks.example.com/").is_ok());
    assert_eq!(rules.check("ftp://hooks.example.com/").err(), Some(WebhookUrlError::OnlyHttpAndHttps));
    assert_eq!(HTTPS_ONLY.check("http://hooks.example.com/").err(), Some(WebhookUrlError::OnlyHttps));
}

#[test]
fn an_allowed_network_opens_exactly_its_addresses() {
    let allowed = [network("10.1.0.0/16")];
    let rules = WebhookUrlRules { allow_http: false, allowed_networks: &allowed };
    let cases = [
        ("https://10.1.2.3/", true),
        ("https://[::ffff:10.1.2.3]/", true),
        ("https://localhost/", true),
        ("https://10.2.0.1/", false),
        ("https://[::ffff:10.2.0.1]/", false),
        ("https://169.254.169.254/", false),
        ("https://127.0.0.1/", false),
    ];
    for (text, is_accepted) in cases {
        assert_eq!(rules.check(text).is_ok(), is_accepted, "{text}");
    }
}
