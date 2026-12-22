use std::collections::BTreeMap;

use eggmail_server::settings::simple_variables::{SimpleVariables, translate};
use eggmail_server::settings::tls::{LETS_ENCRYPT_STAGING_URL, ZERO_SSL_URL};
use eggmail_storage::StorageBackend;

use crate::settings_rig::{Deployment, environment};

const HOST_NAME: (&str, &str) = ("EGGMAIL_HOSTNAME", "mail.example.com");
const ACME_EMAIL: (&str, &str) = ("EGGMAIL_ACME_EMAIL", "ops@example.com");

fn translated(variables: &[(&str, &str)]) -> SimpleVariables {
    translate(&environment(variables))
}

fn values(variables: &[(&str, &str)]) -> BTreeMap<String, String> {
    let result = translated(variables);
    assert!(result.problems.is_empty(), "{variables:?}: {:?}", result.problems);
    result.values.into_iter().collect()
}

fn only_problem(variables: &[(&str, &str)]) -> String {
    let mut problems = translated(variables).problems;
    assert_eq!(problems.len(), 1, "{variables:?}: {problems:?}");
    problems.remove(0)
}

fn is_refused(variables: &[(&str, &str)], part: &str) {
    let problem = only_problem(variables);
    assert!(problem.contains(part), "{variables:?}: {part} is not in {problem}");
}

#[test]
fn blank_and_missing_variables_change_nothing() {
    for variables in [
        &[][..],
        &[("EGGMAIL_HOSTNAME", ""), ("EGGMAIL_ACME_EMAIL", "  "), ("EGGMAIL_DATABASE", ""), ("EGGMAIL_RELAY", " ")],
    ] {
        assert!(values(variables).is_empty(), "{variables:?}");
    }
}

#[test]
fn the_host_name_is_normalized() {
    assert_eq!(values(&[("EGGMAIL_HOSTNAME", "  Mail.Example.COM. ")])["Hostname"], "mail.example.com");
}

#[test]
fn a_host_name_that_cannot_be_one_is_refused() {
    for name in [
        "https://mail.example.com",
        "mail.example.com:587",
        "203.0.113.5",
        "mail example.com",
        "bob@example.com",
        "-bad.example.com",
    ] {
        let variables = [("EGGMAIL_HOSTNAME", name)];
        is_refused(&variables, "EGGMAIL_HOSTNAME");
        assert!(translated(&variables).values.is_empty(), "{name}");
    }
}

#[test]
fn a_host_name_and_an_email_turn_certificates_on_for_that_name() {
    let both = values(&[HOST_NAME, ACME_EMAIL]);
    assert_eq!(both["Acme:Enabled"], "true");
    assert_eq!(both["Acme:Email"], "ops@example.com");
    assert_eq!(both["Acme:Domains"], "mail.example.com");
    assert!(!both.contains_key("Acme:Directory"));
    assert!(!values(&[HOST_NAME]).contains_key("Acme:Enabled"));
}

#[test]
fn the_documented_recipe_is_valid_and_a_dns_token_selects_the_dns_challenge() {
    let settings = Deployment::new().with_environment(&[HOST_NAME, ACME_EMAIL]).settings();
    assert!(settings.acme.enabled && settings.acme.uses_http());
    assert_eq!(settings.acme.domains, ["mail.example.com"]);
    assert_eq!(settings.acme.email.as_deref(), Some("ops@example.com"));

    let with_token = [HOST_NAME, ACME_EMAIL, ("CLOUDFLARE_API_TOKEN", "cf")];
    assert!(Deployment::new().with_environment(&with_token).settings().acme.uses_dns());

    let with_staging = [HOST_NAME, ACME_EMAIL, ("EGGMAIL_ACME_STAGING", "true")];
    let authority = Deployment::new().with_environment(&with_staging).settings().acme.authority_url();
    assert_eq!(authority.as_deref(), Some(LETS_ENCRYPT_STAGING_URL));
}

#[test]
fn an_email_that_cannot_lead_to_a_certificate_is_refused() {
    is_refused(&[ACME_EMAIL], "EGGMAIL_ACME_EMAIL needs EGGMAIL_HOSTNAME");
    is_refused(&[("EGGMAIL_HOSTNAME", "mail"), ACME_EMAIL], "no dot");
    for email in ["not-an-email", "a@b@example.com", "ops@localhost"] {
        is_refused(&[HOST_NAME, ("EGGMAIL_ACME_EMAIL", email)], "EGGMAIL_ACME_EMAIL");
    }

    let problems = Deployment::new().with_environment(&[ACME_EMAIL]).load().problems;
    assert!(problems.iter().any(|problem| problem.contains("needs EGGMAIL_HOSTNAME")), "{problems:?}");
}

#[test]
fn a_certificate_authority_is_chosen_by_staging_or_by_directory() {
    let with = |name, value| values(&[HOST_NAME, ACME_EMAIL, (name, value)]);
    assert_eq!(with("EGGMAIL_ACME_STAGING", "true")["Acme:Directory"], "LetsEncryptStaging");
    assert_eq!(with("EGGMAIL_ACME_DIRECTORY", "https://ca.internal/dir")["Acme:Directory"], "https://ca.internal/dir");
    assert!(!with("EGGMAIL_ACME_STAGING", "false").contains_key("Acme:Directory"));

    let both = [("EGGMAIL_ACME_STAGING", "true"), ("EGGMAIL_ACME_DIRECTORY", "https://ca/dir")];
    is_refused(&both, "two different CAs");
    is_refused(&[("EGGMAIL_ACME_DIRECTORY", "ca.internal/dir")], "EGGMAIL_ACME_DIRECTORY");
    is_refused(&[("EGGMAIL_ACME_STAGING", "yes")], "EGGMAIL_ACME_STAGING");
}

#[test]
fn a_certificate_authority_without_certificates_is_refused_unless_they_are_on_some_other_way() {
    let staging = [("EGGMAIL_ACME_STAGING", "true")];
    let alone = Deployment::new().with_environment(&staging).load();
    assert!(alone.problems.iter().any(|problem| problem.contains("ACME stays off")), "{:?}", alone.problems);

    let arguments = ["--Acme:Enabled=true", "--Acme:Domains=mx.example.org", "--Acme:CloudflareApiToken=x"];
    let enabled = Deployment::new().with_environment(&staging).with_arguments(&arguments).settings();
    assert_eq!(enabled.acme.authority_url().as_deref(), Some(LETS_ENCRYPT_STAGING_URL));
}

#[test]
fn a_dns_token_is_given_as_a_value_or_as_a_file() {
    let token = values(&[("CLOUDFLARE_API_TOKEN", "cf-token")]);
    assert_eq!((token["Acme:CloudflareApiToken"].as_str(), token["Acme:Challenge"].as_str()), ("cf-token", "Dns01"));
    let file = values(&[("CLOUDFLARE_API_TOKEN_FILE", "/run/secrets/cf")]);
    assert_eq!(file["Acme:CloudflareApiTokenFile"], "/run/secrets/cf");
    assert_eq!(file["Acme:Challenge"], "Dns01");
    is_refused(&[("CLOUDFLARE_API_TOKEN", "a"), ("CLOUDFLARE_API_TOKEN_FILE", "/b")], "Set only one");
}

#[test]
fn the_first_administrator_is_only_mapped_and_trimmed() {
    let plain = values(&[("EGGMAIL_ADMIN_USER", "owner"), ("EGGMAIL_ADMIN_PASSWORD", "  correct horse battery\n")]);
    assert_eq!(plain["Dashboard:BootstrapAdminUser"], "owner");
    assert_eq!(plain["Dashboard:BootstrapAdminPassword"], "correct horse battery");
    let file = values(&[("EGGMAIL_ADMIN_PASSWORD_FILE", "/run/secrets/pw")]);
    assert_eq!(file["Dashboard:BootstrapAdminPasswordFile"], "/run/secrets/pw");
}

#[test]
fn an_unusable_administrator_password_does_not_block_the_other_commands() {
    let variables = [
        ("EGGMAIL_ADMIN_PASSWORD", "short"),
        ("EGGMAIL_ADMIN_PASSWORD_FILE", "/x"),
        ("EGGMAIL_ADMIN_USER", "a b\tc"),
    ];
    Deployment::new().with_environment(&variables).settings();
}

#[test]
fn domains_are_lower_cased_and_listed_once() {
    let listed = values(&[("EGGMAIL_DOMAINS", "Example.com, example.org;example.com")]);
    assert_eq!(listed["Domains:Bootstrap"], "example.com,example.org");
    for text in ["https://example.com", "me@example.com", "localhost", ","] {
        is_refused(&[("EGGMAIL_DOMAINS", text)], "EGGMAIL_DOMAINS");
    }
}

#[test]
fn a_database_switches_to_postgres() {
    for connection in [
        "Host=db;Database=eggmail;Username=eggmail;Password=pw",
        "postgres://egg%40mail:p%2Fw%3A1@db.example.com:6432/mail?sslmode=require",
        "postgres://u:p@db/mail?application_name=x",
    ] {
        let mapped = values(&[("EGGMAIL_DATABASE", connection)]);
        assert_eq!(mapped["Storage:Backend"], "Postgres");
        assert_eq!(mapped["Storage:Postgres:RuntimeConnectionString"], connection);
        assert_eq!(mapped.len(), 2);
    }
}

#[test]
fn an_unusable_database_is_refused() {
    for connection in [
        "postgres://db.example.com/mail",
        "Host=db;Database=eggmail",
        "Database=eggmail;Username=u",
        "this is not a connection string",
        "postgres://u:p@db/mail?sslmode=sometimes",
    ] {
        let problem = only_problem(&[("EGGMAIL_DATABASE", connection)]);
        assert!(problem.starts_with("EGGMAIL_DATABASE:"), "{problem}");
    }
}

#[test]
fn a_relay_is_a_host_and_a_port_with_an_optional_login() {
    let address = "smtp.relay.example:587";
    assert_eq!(values(&[("EGGMAIL_RELAY", address)])["Delivery:Relay:Address"], address);
    let login = values(&[
        ("EGGMAIL_RELAY", address),
        ("EGGMAIL_RELAY_USER", "u"),
        ("EGGMAIL_RELAY_PASSWORD_FILE", "/run/secrets/relay"),
    ]);
    assert_eq!(login["Delivery:Relay:User"], "u");
    assert_eq!(login["Delivery:Relay:PasswordFile"], "/run/secrets/relay");
}

#[test]
fn a_relay_that_is_no_host_and_port_is_refused() {
    for address in [
        "smtp.relay.example",
        "smtp.relay.example:0",
        "smtp.relay.example:70000",
        "203.0.113.5:587",
        "smtp://smtp.relay.example:587",
    ] {
        let problem = only_problem(&[("EGGMAIL_RELAY", address)]);
        assert!(problem.starts_with("EGGMAIL_RELAY:"), "{problem}");
    }

    let with_login = only_problem(&[("EGGMAIL_RELAY", "relayuser:SECRETPW@smtp.relay.example:587")]);
    assert!(with_login.contains("EGGMAIL_RELAY_USER") && !with_login.contains("SECRETPW"), "{with_login}");
}

#[test]
fn the_parts_of_a_relay_login_need_each_other_and_the_relay() {
    let relay = ("EGGMAIL_RELAY", "h.example:587");
    let (user, password) = (("EGGMAIL_RELAY_USER", "u"), ("EGGMAIL_RELAY_PASSWORD", "p"));
    is_refused(&[user], "without EGGMAIL_RELAY");
    is_refused(&[relay, password], "needs EGGMAIL_RELAY_USER");
    is_refused(&[relay, user], "needs EGGMAIL_RELAY_PASSWORD");
    is_refused(&[relay, user, password, ("EGGMAIL_RELAY_PASSWORD_FILE", "/f")], "both set");
}

#[test]
fn a_problem_names_the_variable_and_never_repeats_its_value() {
    for (variable, value) in [
        ("EGGMAIL_RELAY", "relayuser:SECRETPW@smtp.relay.example:587"),
        ("EGGMAIL_RELAY", "smtp://relayuser:SECRETPW@smtp.relay.example:587"),
        ("EGGMAIL_RELAY", "SECRETPW"),
        ("EGGMAIL_DATABASE", "SECRETPW"),
        ("EGGMAIL_DATABASE", "Host=db;Password=SECRETPW;Bogus=1"),
        ("EGGMAIL_DATABASE", "Host=db;Password=SECRETPW;Port=notanumber;Username=u"),
        ("EGGMAIL_DATABASE", "Host=db;Password=SECRETPW"),
        ("EGGMAIL_DATABASE", "Password=SECRETPW;Username=u"),
        ("EGGMAIL_DATABASE", "postgres://u:SECRETPW@/db"),
        ("EGGMAIL_DATABASE", "postgres://u:SECRETPW@db/x?sslmode=SECRETPW"),
        ("EGGMAIL_DATABASE", "postgres://u:SECRETPW@db/x?target_session_attrs=SECRETPW"),
        ("EGGMAIL_DATABASE", "postgres://u:SECRETPW@[::bad"),
        ("EGGMAIL_DATABASE", "Host=db;Password=SECRETPW;Username=u;Ssl Mode=SECRETPW"),
        ("EGGMAIL_HOSTNAME", "https://user:SECRETPW@mail.example.com"),
        ("EGGMAIL_ACME_EMAIL", "SECRETPW"),
        ("EGGMAIL_ACME_DIRECTORY", "ca.example/SECRETPW"),
        ("EGGMAIL_DOMAINS", "https://user:SECRETPW@example.com"),
    ] {
        let others: &[_] = if variable.starts_with("EGGMAIL_ACME") { &[HOST_NAME] } else { &[] };
        let loaded = Deployment::new().with_environment(others).with_environment(&[(variable, value)]).load();
        assert!(!loaded.is_valid(), "{variable}={value} was accepted");
        assert!(loaded.problems.iter().all(|problem| !problem.contains("SECRETPW")), "{:?}", loaded.problems);
        assert!(loaded.problems.iter().any(|problem| problem.contains(variable)), "{:?}", loaded.problems);
    }
}

#[test]
fn the_variables_reach_the_settings_and_lock_their_keys() {
    let connection = "Host=db;Database=eggmail;Username=eggmail;Password=pw";
    let loaded = Deployment::new()
        .with_environment(&[
            HOST_NAME,
            ACME_EMAIL,
            ("CLOUDFLARE_API_TOKEN", "cf"),
            ("EGGMAIL_ADMIN_USER", "owner"),
            ("EGGMAIL_DATABASE", connection),
            ("EGGMAIL_RELAY", "smtp.relay.example:587"),
        ])
        .load();
    assert!(loaded.is_valid(), "{:?}", loaded.problems);
    let settings = &loaded.settings;
    assert_eq!(settings.host_name, "mail.example.com");
    assert_eq!(settings.acme.cloudflare_token.as_deref(), Some("cf"));
    assert_eq!(settings.first_administrator.user_name, "owner");
    assert_eq!(settings.storage.backend, StorageBackend::Postgres);
    assert_eq!(settings.storage.postgres.runtime_connection_string.as_deref(), Some(connection));
    assert_eq!(settings.delivery.relay.address.as_deref(), Some("smtp.relay.example:587"));
    assert!(loaded.is_locked("Hostname"));
}

#[test]
fn the_variable_for_an_authority_wins_over_a_directory_in_a_file() {
    let file = r#"{ "Acme": { "DirectoryUrl": "https://file.example/directory" } }"#;
    let authority = |variables: &[(&str, &str)], arguments: &[&str]| {
        let deployment = Deployment::new().with_settings_file(file).with_environment(variables);
        deployment.with_arguments(arguments).settings().acme.authority_url().expect("an authority is set")
    };
    let staging = [HOST_NAME, ACME_EMAIL, ("EGGMAIL_ACME_STAGING", "true")];
    let zero_ssl = [HOST_NAME, ACME_EMAIL, ("EGGMAIL_ACME_DIRECTORY", "ZeroSsl")];
    assert_eq!(authority(&staging, &[]), LETS_ENCRYPT_STAGING_URL);
    assert_eq!(authority(&zero_ssl, &[]), ZERO_SSL_URL);
    let on_command_line = ["--Acme:Directory=https://cli.example/directory"];
    assert_eq!(authority(&staging, &on_command_line), "https://cli.example/directory");
    assert_eq!(authority(&[], &[]), "https://file.example/directory");
}
