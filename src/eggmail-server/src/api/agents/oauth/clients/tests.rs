use std::net::IpAddr;
use std::time::Duration;

use super::{document_url, is_same_redirect, is_usable_redirect};

#[test]
fn a_code_is_sent_only_to_a_web_page_an_app_or_this_computer() {
    let usable = [
        "https://claude.ai/api/mcp/auth_callback",
        "http://localhost:3000/callback",
        "http://127.0.0.1/callback?x=1",
        "http://[::1]:8080/",
        "cursor://anysphere.cursor-retrieval/oauth/callback",
        "com.example.app:/oauth",
    ];
    for uri in usable {
        assert!(is_usable_redirect(uri), "{uri}");
    }

    let long = format!("https://a.example/{}", "x".repeat(2000));
    let refused = [
        "http://a.example/callback",
        "https://user:secret@a.example/",
        "https://a.example/#part",
        "javascript:alert(1)",
        "data:text/html,x",
        "file:///etc/passwd",
        "/callback",
        "",
        "http://localhost.evil.example/",
        &long,
    ];
    for uri in refused {
        assert!(!is_usable_redirect(uri), "{uri}");
    }
}

#[test]
fn only_the_port_of_an_app_on_this_computer_may_differ() {
    let same = [
        ("https://a.example/cb", "https://a.example/cb"),
        ("http://127.0.0.1/cb", "http://127.0.0.1:51004/cb"),
        ("http://localhost:1234/cb", "http://localhost/cb"),
    ];
    for (registered, asked) in same {
        assert!(is_same_redirect(registered, asked), "{asked}");
    }

    let different = [
        ("https://a.example/cb", "https://a.example:444/cb"),
        ("https://a.example/cb", "https://a.example/cb/"),
        ("https://a.example/cb", "https://a.example/cb?x=1"),
        ("http://127.0.0.1/cb", "http://127.0.0.1:51004/other"),
        ("http://127.0.0.1/cb", "http://localhost/cb"),
        ("http://localhost/cb", "https://localhost/cb"),
        ("app:/cb", "app:/other"),
    ];
    for (registered, asked) in different {
        assert!(!is_same_redirect(registered, asked), "{asked}");
    }
}

#[test]
fn a_client_id_is_the_address_of_a_document_only_when_it_is_written_plainly() {
    assert!(document_url("https://app.example/oauth/client.json").is_some());
    for id in [
        "https://app.example/",
        "https://app.example",
        "http://app.example/client.json",
        "https://app.example/a/../client.json",
        "https://APP.example/client.json",
        "https://me@app.example/client.json",
        "https://app.example/client.json#1",
        "egmc_0123",
    ] {
        assert!(document_url(id).is_none(), "{id}");
    }
}
