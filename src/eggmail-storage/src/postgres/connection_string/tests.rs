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
    for text in
        ["postgres://mail:secret@db.example:5433/eggmail", "host=db.example port=5433 user=mail dbname=eggmail"]
    {
        let connection = parsed(text);
        assert_eq!(servers(&connection), [server("db.example", 5433)], "{text}");
        assert_eq!(connection.user(), Some("mail"), "{text}");
        assert_eq!(connection.config().get_dbname(), Some("eggmail"), "{text}");
    }
}

#[test]
fn a_url_says_how_long_connecting_may_take() {
    assert_eq!(parsed("postgres://mail@db/egg").connect_timeout, Duration::from_secs(15));
    assert_eq!(parsed("postgres://mail@db/egg?connect_timeout=4").connect_timeout, Duration::from_secs(4));
}

#[test]
fn a_url_says_how_the_server_is_checked() {
    for (query, verification) in [
        ("", ServerVerification::None),
        ("?sslmode=require", ServerVerification::None),
        ("?sslmode=verify-ca", ServerVerification::Authority),
        ("?application_name=mail&sslmode=verify-full", ServerVerification::AuthorityAndName),
    ] {
        let connection = parsed(&format!("postgres://mail:secret@db.example/eggmail{query}"));
        assert_eq!(connection.verification(), verification, "{query}");
        assert_eq!(connection.config().get_dbname(), Some("eggmail"), "{query}");
    }

    assert!(ConnectionString::parse("postgres://mail:secret@db.example/eggmail?sslmode=maybe").is_err());
}

#[test]
fn a_connection_string_may_leave_out_the_server() {
    for (text, names_a_server) in [
        ("Host=a;Username=mail", true),
        ("Username=mail", false),
        ("Host=;Username=mail", false),
        ("postgres://mail@a/eggmail", true),
        ("postgres:///eggmail", false),
    ] {
        assert_eq!(parsed(text).names_a_server(), names_a_server, "{text}");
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

#[test]
fn a_connection_moves_to_another_server_with_everything_else_kept() {
    let named = "Host=old;Port=5433;Username=mail;Password=\"a;b\"\"c d\";Database=eggmail;SSL Mode=VerifyFull;\
                 Root Certificate=/etc/ca.pem;Application Name=node 1;\
                 Maximum Pool Size=12;Command Timeout=45;Timeout=3";
    let moved = parsed(&parsed(named).on_server("new", None, "egg"));
    assert_eq!(servers(&moved), [server("new", 5433)]);
    let config = moved.config();
    assert_eq!((config.get_dbname(), config.get_user()), (Some("egg"), Some("mail")));
    assert_eq!(config.get_password(), Some(b"a;b\"c d".as_slice()));
    assert_eq!(config.get_application_name(), Some("node 1"));
    assert_eq!(moved.verification, ServerVerification::AuthorityAndName);
    assert_eq!(moved.root_certificate, Some(PathBuf::from("/etc/ca.pem")));
    assert_eq!((moved.max_pool_size, moved.command_timeout), (Some(12), Some(Duration::from_secs(45))));
    assert_eq!(moved.connect_timeout, Duration::from_secs(3));

    let url = parsed("postgres://mail:p%40ss@old/eggmail?sslmode=require").on_server("new", Some(6000), "egg");
    let moved = parsed(&url);
    assert_eq!(servers(&moved), [server("new", 6000)]);
    assert_eq!(moved.config().get_password(), Some(b"p@ss".as_slice()));
    assert_eq!(moved.config().get_ssl_mode(), SslMode::Require);
    assert_eq!(servers(&parsed(&parsed("").on_server("new", None, "egg"))), [server("new", 5432)]);
}
