use std::path::PathBuf;
use std::time::Duration;

use tokio_postgres::config::{Host, SslMode};

use super::{ConnectionString, ServerVerification};
use crate::error::StorageErrorKind;

fn parsed(text: &str) -> ConnectionString {
    ConnectionString::parse(text).unwrap_or_else(|error| panic!("{text}: {error}"))
}

fn servers(connection: &ConnectionString) -> Vec<(String, u16)> {
    let names = connection.config().get_hosts().iter().map(|host| match host {
        Host::Tcp(name) => name.clone(),
        #[cfg(unix)]
        Host::Unix(path) => path.display().to_string(),
    });
    names.zip(connection.config().get_ports().iter().copied()).collect()
}

fn server(name: &str, port: u16) -> (String, u16) {
    (name.to_owned(), port)
}

#[test]
fn named_settings_are_read_in_any_case_and_order() {
    let connection = parsed(
        "HOST=db.example; port=5433;User Id=mail;Password=\"a;b\"\"c\";Database=eggmail;Application Name=node 1;\
         Maximum Pool Size=12;Command Timeout=45;Timeout=3;",
    );
    let config = connection.config();
    assert_eq!(servers(&connection), [server("db.example", 5433)]);
    assert_eq!(connection.user(), Some("mail"));
    assert_eq!(config.get_password(), Some(b"a;b\"c".as_slice()));
    assert_eq!(config.get_dbname(), Some("eggmail"));
    assert_eq!(config.get_application_name(), Some("node 1"));
    assert_eq!(connection.max_pool_size, Some(12));
    assert_eq!(connection.command_timeout, Some(Duration::from_secs(45)));
    assert_eq!(connection.connect_timeout, Duration::from_secs(3));
}

#[test]
fn every_server_of_a_list_gets_a_port() {
    for (text, expected) in [
        ("Username=mail", vec![server("localhost", 5432)]),
        ("Host=a", vec![server("a", 5432)]),
        ("Server=a:6000", vec![server("a", 6000)]),
        ("Host=a:6000, b;Port=7000", vec![server("a", 6000), server("b", 7000)]),
        ("Host=::1", vec![server("::1", 5432)]),
    ] {
        assert_eq!(servers(&parsed(text)), expected, "{text}");
    }
}

#[test]
fn the_ssl_mode_says_what_is_checked_about_the_server() {
    for (mode, ssl_mode, verification) in [
        ("Disable", SslMode::Disable, ServerVerification::None),
        ("Prefer", SslMode::Prefer, ServerVerification::None),
        ("Require", SslMode::Require, ServerVerification::None),
        ("VerifyCA", SslMode::Require, ServerVerification::Authority),
        ("verify-full", SslMode::Require, ServerVerification::AuthorityAndName),
    ] {
        let connection = parsed(&format!("Host=a;SSL Mode={mode};Root Certificate=/etc/ca.pem"));
        assert_eq!(connection.config().get_ssl_mode(), ssl_mode, "{mode}");
        assert_eq!(connection.verification(), verification, "{mode}");
        assert_eq!(connection.root_certificate, Some(PathBuf::from("/etc/ca.pem")));
    }
}

#[test]
fn the_native_forms_are_accepted_too() {
    for text in ["postgres://mail:secret@db.example:5433/eggmail", "host=db.example port=5433 user=mail dbname=eggmail"] {
        let connection = parsed(text);
        assert_eq!(servers(&connection), [server("db.example", 5433)], "{text}");
        assert_eq!(connection.user(), Some("mail"), "{text}");
        assert_eq!(connection.config().get_dbname(), Some("eggmail"), "{text}");
    }
}

#[test]
fn a_mistake_is_refused_without_repeating_the_password() {
    for (text, part) in [
        ("Host=a;Password=hidden;Port=many", "Port"),
        ("Host=a;Password=hidden;SSL Mode=maybe", "SSL Mode"),
        ("Host=a;Password=hidden;Maximum Pool Size=-1", "Maximum Pool Size"),
        ("Host=a;Password=\"hidden", "quote"),
        ("Host=a;Password=hidden;nonsense", "name=value"),
        ("postgres://mail:hidden@a:port/eggmail", "cannot be read"),
    ] {
        let refused = ConnectionString::parse(text).err().unwrap_or_else(|| panic!("{part} is accepted"));
        assert_eq!(refused.kind(), StorageErrorKind::InvalidInput, "{part}");
        let explanation = refused.to_string();
        assert!(explanation.contains(part), "{explanation}");
        assert!(!explanation.contains("hidden"), "{explanation}");
    }
}
