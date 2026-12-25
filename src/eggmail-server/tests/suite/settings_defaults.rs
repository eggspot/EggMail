use std::collections::BTreeMap;
use std::time::Duration;

use eggmail_server::settings::LoadedSettings;
use eggmail_server::settings::api::CookieSecurity;
use eggmail_server::settings::mail_clients::MailServers;
use eggmail_server::settings::tls::{AcmeChallenge, LETS_ENCRYPT_URL};
use eggmail_server::settings::virus_scan::{InfectedMailRule, WhenUnavailable};
use eggmail_smtp_server::{ListenerMode, ListenerRole};
use eggmail_storage::StorageOptions;
use eggmail_storage::options::{HistoryMode, QueuePersistence, SqliteSyncMode, StorageBackend};

use crate::settings_rig::{loaded, names_a_problem, problems, valid};

const DAY: Duration = Duration::from_hours(24);

#[test]
fn nothing_configured_gives_the_documented_defaults() {
    let settings = valid(&[]);
    let storage = &settings.storage;
    assert_eq!(storage.backend, StorageBackend::Sqlite);
    assert_eq!(storage.history.mode, HistoryMode::Full);
    assert_eq!(storage.sqlite.sync_mode, SqliteSyncMode::Off);
    assert_eq!(storage.sqlite.config_sync_mode, SqliteSyncMode::Full);
    assert_eq!(storage.content.retention_days, 7);
    assert_eq!(storage.queue.max_lifetime, DAY * 5);
    assert_eq!(storage.retention.metadata_days, 30);
    assert_eq!(storage.retention.webhook_outbox_days, 7);
    assert_eq!(settings.smtp.max_message_size, 25 * 1024 * 1024);
    assert_eq!(settings.switch.quiesce_timeout, Duration::from_secs(30));
    assert_eq!((settings.dashboard.http_port, settings.dashboard.https_port), (8080, 8443));
    assert_eq!(settings.delivery.max_idle_connections_per_target, 2);
    assert_eq!(settings.delivery.throttle.max_messages_per_connection, 100);
    assert_eq!(settings.secrets.bounce_key_rotation_days, 90);
    assert_eq!(settings.storage, StorageOptions::default());
}

#[test]
fn receiving_mail_is_off_and_generous_by_default() {
    let inbound = valid(&[]).inbound;
    assert!(!inbound.enabled);
    assert_eq!(inbound.max_message_size, None);
    assert_eq!((inbound.max_messages_per_minute, inbound.max_messages_per_minute_per_remote), (600, 60));
    assert_eq!((inbound.max_stored_bytes_per_domain, inbound.max_stored_bytes_per_tenant), (2 << 30, 10 << 30));
    assert_eq!((inbound.max_recipients, inbound.srs_max_age_days), (20, 21));
    assert_eq!(inbound.connection_share(2000), 1000);
    assert_eq!(inbound.connection_share(100), 50);
    assert_eq!(inbound.memory_share(100 << 20), 50 << 20);
    assert_eq!(inbound.memory_per_network(10_000_000), 45_000_000);
    assert_eq!(inbound.memory_per_network(1024), 2 << 20);
}

#[test]
fn the_default_listeners_use_the_documented_ports() {
    let listeners = valid(&[]).smtp.listeners;
    let of = |name: &str| listeners[name];
    let expected = [
        ("submission", 5587, ListenerMode::StartTls, ListenerRole::Submission, true),
        ("submissions", 4465, ListenerMode::Implicit, ListenerRole::Submission, true),
        ("alternate", 2525, ListenerMode::StartTls, ListenerRole::Submission, true),
        ("alternate-587", 2587, ListenerMode::StartTls, ListenerRole::Submission, false),
        ("alternate-465", 2465, ListenerMode::Implicit, ListenerRole::Submission, false),
        ("bounce", 2526, ListenerMode::StartTls, ListenerRole::Bounce, true),
    ];
    assert_eq!(listeners.len(), expected.len());
    for (name, port, mode, role, enabled) in expected {
        let listener = of(name);
        assert_eq!(
            (listener.port, listener.mode, listener.role, listener.enabled),
            (port, mode, role, enabled),
            "{name}"
        );
        assert_eq!(listener.requires_auth, role == ListenerRole::Submission, "{name}");
    }
}

#[test]
fn mail_apps_are_served_by_default() {
    let settings = valid(&[]);
    let imap = &settings.imap;
    assert!(imap.enabled && imap.bind_address.is_unspecified());
    assert_eq!((imap.port, imap.max_connections, imap.max_connections_per_network), (4993, 5000, 200));
    assert_eq!((imap.max_memory, imap.max_memory_per_network), (256 << 20, 128 << 20));
    assert_eq!(imap.inactivity_timeout, Duration::from_mins(30));
}

#[test]
fn mail_apps_are_told_the_public_name_and_ports() {
    let servers_with = |values: &[(&str, &str)]| MailServers::of_settings(&valid(values));
    let servers = |host: &str, imap_port, submission_port| {
        Some(MailServers { host: host.to_owned(), imap_port, submission_port })
    };
    let host = ("Hostname", "mx.example.com");
    assert_eq!(servers_with(&[host]), servers("mx.example.com", Some(993), 465));
    assert_eq!(servers_with(&[host, ("Imap:Enabled", "false")]), servers("mx.example.com", None, 465));
    let published = [
        host,
        ("MailClients:Hostname", "Mail.Example.com"),
        ("MailClients:ImapPort", "4993"),
        ("MailClients:SubmissionPort", "4465"),
    ];
    assert_eq!(servers_with(&published), servers("mail.example.com", Some(4993), 4465));
    assert_eq!(servers_with(&[("Hostname", "localhost")]), None);
}

#[test]
fn a_listener_setting_changes_only_itself() {
    let listeners = valid(&[
        ("Smtp:Listeners:submission:Port", "587"),
        ("Smtp:Listeners:alternate-587:Enabled", "true"),
        ("Smtp:Listeners:custom:Port", "9999"),
        ("Smtp:Listeners:custom:Mode", "Plain"),
        ("Smtp:Listeners:custom:AuthRequired", "false"),
    ])
    .smtp
    .listeners;
    let submission = listeners["submission"];
    assert_eq!((submission.port, submission.mode, submission.requires_auth), (587, ListenerMode::StartTls, true));
    assert!(listeners["alternate-587"].enabled);
    let custom = listeners["custom"];
    assert_eq!((custom.port, custom.mode, custom.role), (9999, ListenerMode::Plain, ListenerRole::Submission));
}

#[test]
fn storage_settings_are_read() {
    let settings = valid(&[
        ("Storage:Backend", "Postgres"),
        ("Storage:Postgres:RuntimeConnectionString", "Host=x"),
        ("Mail:Database:Migrate", "Never"),
        ("History:Mode", "StatsOnly"),
        ("Sqlite:SyncMode", "Full"),
        ("Sqlite:ConfigSyncMode", "Normal"),
        ("Sqlite:QueuePersistence", "Memory"),
        ("Content:Mode", "None"),
        ("Content:RetentionDays", "14"),
        ("Queue:MaxLifetime", "2.00:00:00"),
        ("Stats:HourlyRetentionDays", "0"),
        ("Webhooks:OutboxRetentionDays", "0"),
        ("Retention:MetadataDays", "90"),
        ("Retention:UsageDays", "730"),
        ("Smtp:MaxMessageSize", "1048576"),
    ]);
    let storage = &settings.storage;
    assert_eq!(storage.backend, StorageBackend::Postgres);
    assert_eq!(storage.postgres.runtime_connection_string.as_deref(), Some("Host=x"));
    assert!(!storage.postgres.auto_migrate);
    assert_eq!(storage.history.mode, HistoryMode::StatsOnly);
    assert_eq!(storage.sqlite.sync_mode, SqliteSyncMode::Full);
    assert_eq!(storage.sqlite.config_sync_mode, SqliteSyncMode::Normal);
    assert_eq!(storage.sqlite.queue_persistence, QueuePersistence::Memory);
    assert!(!storage.content.retain);
    assert_eq!(storage.content.retention_days, 14);
    assert_eq!(storage.queue.max_lifetime, DAY * 2);
    assert_eq!((storage.retention.stats_hourly_days, storage.retention.webhook_outbox_days), (0, 0));
    assert_eq!((storage.retention.metadata_days, storage.retention.usage_days), (90, 730));
    assert_eq!(settings.smtp.max_message_size, 1_048_576);
}

#[test]
fn storage_tuning_is_read_for_both_backends() {
    let storage = valid(&[
        ("Storage:Postgres:PartitionsAheadDays", "14"),
        ("Storage:Postgres:StatsFlushInterval", "00:00:05"),
        ("Storage:Postgres:RetentionDeleteBatchSize", "1000"),
        ("Storage:Postgres:RetentionDeletePause", "00:00:00.100"),
        ("Storage:Postgres:CommandTimeoutSeconds", "60"),
        ("Storage:Postgres:MaxPoolSize", "12"),
        ("Storage:Postgres:PressureWindow", "00:15:00"),
        ("Storage:Postgres:PressureSampleInterval", "00:00:10"),
        ("Storage:Postgres:PressureWaitingPercent", "25"),
        ("Sqlite:StatsFlushInterval", "00:00:20"),
        ("Sqlite:RetentionDeleteBatchSize", "2000"),
        ("Sqlite:RetentionDeletePause", "00:00:00.050"),
        ("Sqlite:PressureQueueDepth", "250"),
        ("Sqlite:PressureQueueDuration", "00:01:00"),
        ("Sqlite:PressureCommitP99", "00:00:00.040"),
        ("Sqlite:PressureWindow", "00:10:00"),
    ])
    .storage;
    let postgres = &storage.postgres;
    assert_eq!((postgres.partitions_ahead_days, postgres.max_pool_size), (14, 12));
    assert_eq!(postgres.retention_delete_batch_size, 1000);
    assert_eq!(postgres.pressure_waiting_percent, 25);
    for (value, expected) in [
        (postgres.stats_flush_interval, Duration::from_secs(5)),
        (postgres.retention_delete_pause, Duration::from_millis(100)),
        (postgres.command_timeout, Duration::from_mins(1)),
        (postgres.pressure_window, Duration::from_mins(15)),
        (postgres.pressure_sample_interval, Duration::from_secs(10)),
        (storage.sqlite.stats_flush_interval, Duration::from_secs(20)),
        (storage.sqlite.retention_delete_pause, Duration::from_millis(50)),
        (storage.sqlite.pressure_queue_duration, Duration::from_mins(1)),
        (storage.sqlite.pressure_commit_p99, Duration::from_millis(40)),
        (storage.sqlite.pressure_window, Duration::from_mins(10)),
    ] {
        assert_eq!(value, expected);
    }

    assert_eq!((storage.sqlite.retention_delete_batch_size, storage.sqlite.pressure_queue_depth), (2000, 250));
}

#[test]
fn a_read_only_connection_is_read_with_its_limits() {
    let key = |name: &str| format!("Storage:Postgres:ReadOnly{name}");
    let postgres = valid(&[
        (&key("ConnectionString"), "Host=replica;Username=reader"),
        (&key("StatementTimeoutSeconds"), "7"),
        (&key("IdleInTransactionTimeoutSeconds"), "8"),
        (&key("MaxPoolSize"), "9"),
    ])
    .storage
    .postgres;
    assert_eq!(postgres.read_only_connection_string.as_deref(), Some("Host=replica;Username=reader"));
    assert_eq!(postgres.read_only_statement_timeout, Duration::from_secs(7));
    assert_eq!(postgres.read_only_idle_in_transaction_timeout, Duration::from_secs(8));
    assert_eq!(postgres.read_only_max_pool_size, 9);
    assert_eq!(valid(&[]).storage.postgres.read_only_connection_string, None);

    names_a_problem(&[(&key("ConnectionString"), "Host=replica")], "must name the role");
    names_a_problem(&[(&key("ConnectionString"), "Host=x;Port=y")], "not a valid connection string");
    for limit in ["StatementTimeoutSeconds", "IdleInTransactionTimeoutSeconds", "MaxPoolSize"] {
        names_a_problem(&[(&key(limit), "0")], limit);
    }
}

#[test]
fn a_value_out_of_range_is_reported_with_its_key() {
    for (key, value) in [
        ("Content:RetentionDays", "0"),
        ("Content:RetentionDays", "5"),
        ("Content:RetentionDays", "31"),
        ("Content:MaxStoredBodyBytes", "10"),
        ("Retention:MetadataDays", "-1"),
        ("Retention:UsageDays", "-1"),
        ("Stats:DailyRetentionDays", "-5"),
        ("Webhooks:AttemptLogDays", "-1"),
        ("Smtp:MaxRecipients", "0"),
        ("Smtp:MaxMessageSize", "1023"),
        ("Smtp:Listeners:submission:BindAddress", "not-an-ip"),
        ("Smtp:Listeners:submission:Port", "70000"),
        ("Switch:QuiesceTimeoutSeconds", "0"),
        ("Delivery:Workers", "0"),
        ("Delivery:MaxIdleConnectionsPerTarget", "-1"),
        ("Delivery:MaxIdleConnectionsPerTarget", "257"),
        ("Delivery:Throttle:MaxMessagesPerConnection", "0"),
        ("Delivery:PublicSendingIp", "mail.example.com"),
        ("Webhooks:UserAgent", "a\nb"),
        ("Backup:IntervalHours", "0"),
        ("Backup:Keep", "0"),
        ("Storage:Postgres:PartitionsAheadDays", "-1"),
        ("Storage:Postgres:RetentionDeleteBatchSize", "0"),
        ("Storage:Postgres:CommandTimeoutSeconds", "0"),
        ("Storage:Postgres:StatsFlushInterval", "-00:00:01"),
        ("Storage:Postgres:MaxPoolSize", "0"),
        ("Storage:Postgres:PressureSampleInterval", "00:00:00.500"),
        ("Storage:Postgres:PressureWindow", "00:00:01"),
        ("Storage:Postgres:PressureWindow", "06:00:00"),
        ("Storage:Postgres:PressureWaitingPercent", "0"),
        ("Storage:Postgres:PressureWaitingPercent", "101"),
        ("Sqlite:RetentionDeleteBatchSize", "0"),
        ("Sqlite:StatsFlushInterval", "-00:00:01"),
        ("Sqlite:PressureQueueDepth", "0"),
        ("Sqlite:PressureQueueDepth", "8193"),
        ("Sqlite:PressureQueueDuration", "-00:00:01"),
        ("Sqlite:PressureCommitP99", "00:00:00"),
        ("Sqlite:PressureWindow", "00:00:00"),
        ("Api:MaxBodyBytes", "0"),
        ("Api:SessionLifetime", "00:00:00"),
        ("Api:SessionIdleTimeout", "-00:01:00"),
        ("Api:RememberedSessionLifetime", "00:00:00"),
        ("Api:MaxWebhooksPerTenant", "0"),
        ("Api:MetricsAllowedNetworks", "10.0.0.0/8, not-a-network"),
        ("Api:AdminKeyAllowedNetworks", "not-a-network"),
        ("Api:AdminKeyPort", "0"),
        ("Api:AdminKeyPort", "8443"),
        ("Api:MaxMailboxesPerTenant", "0"),
        ("Mail:DefaultQuotaBytes", "1048575"),
        ("Mail:DailySendLimit", "1000001"),
        ("Imap:MaxConnections", "0"),
        ("Imap:MaxConnectionsPerIp", "0"),
        ("Imap:MaxInFlightBytes", "1048576"),
        ("Imap:MaxInFlightBytesPerIp", "1048577"),
        ("Imap:InactivityTimeout", "00:29:59"),
        ("Imap:InactivityTimeout", "1.00:00:01"),
        ("Imap:BindAddress", "localhost"),
        ("Imap:Port", "65536"),
        ("MailClients:Hostname", "intranet"),
        ("MailClients:Hostname", "192.0.2.7"),
        ("MailClients:ImapPort", "0"),
        ("MailClients:SubmissionPort", "0"),
        ("Import:MaxConcurrent", "21"),
        ("Import:AllowedNetworks", "mail.internal"),
        ("Import:Microsoft:Tenant", "common/oauth2"),
        ("Import:Microsoft:Tenant", ".."),
        ("Gateway:MaxServersPerPerson", "0"),
        ("Gateway:MaxServersPerPerson", "101"),
        ("Gateway:DailySendLimit", "-1"),
        ("Gateway:MaxHeldMegabytes", "0"),
        ("Gateway:MaxOfflineDays", "31"),
        ("Gateway:MaxHeldDays", "91"),
        ("Platform:Events:Url", "ftp://events.example.com"),
        ("Platform:Events:Url", "https://user@events.example.com"),
        ("Dashboard:TrustedProxies", "10.42.0.0/16, traefik"),
        ("Dashboard:PublicUrl", "mail.example.com"),
        ("Dashboard:PublicUrl", "https://mail.example.com/mail"),
        ("Dashboard:PublicUrl", "https://user@mail.example.com"),
        ("Dashboard:PublicUrl", "https://mail.example.com/?x=1"),
        ("Oidc:Issuer", "http://id.example.com"),
        ("Oidc:Issuer", "https://id.example.com?x=1"),
        ("Oidc:Issuer", "id.example.com"),
        ("Observability:OtlpEndpoint", "collector:4317"),
        ("Observability:OtlpProtocol", "Zipkin"),
        ("Observability:TraceSampleRatio", "1.1"),
        ("Observability:TraceSampleRatio", "NaN"),
        ("Observability:QueueSampleSeconds", "3601"),
        ("Tls:KeyPath", "/k.pem"),
        ("Tls:PollInterval", "00:00:00"),
        ("Domains:DmarcPolicy", "maybe"),
        ("Domains:MtaStsMaxAge", "00:00:59"),
        ("Domains:MtaStsMx", "mail"),
        ("Domains:Bootstrap", "not_a_domain"),
        ("Domains:DmarcReportAddress", "https://example.com/report"),
        ("Domains:TlsReportAddress", "a@example.com;b"),
        ("Inbound:Srs:MaxAgeDays", "501"),
        ("Inbound:MaxRecipients", "0"),
        ("Inbound:MaxTransactionBytes", "1024"),
        ("Inbound:Verification:Timeout", "00:05:01"),
        ("Inbound:Dnsbl:Timeout", "00:00:31"),
        ("Inbound:AuthenticationResultsId", "mail;example"),
        ("Inbound:ApiBaseUrl", "https://user@mail.example.com"),
        ("Inbound:Webhook:MaxTextBytes", "1"),
        ("Inbound:Arc:TrustedSealers", "localhost"),
        ("Inbound:Dnsbl:Zones", "a.b c.d e.f g.h i.j k.l m.n o.p q.r"),
    ] {
        names_a_problem(&[(key, value)], key);
    }
}

#[test]
fn platform_events_need_an_address_and_one_strong_secret() {
    let url = ("Platform:Events:Url", "https://events.example.com/mail");
    let strong = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let endpoint = |secret| valid(&[url, ("Platform:Events:Secret", secret)]).platform.events_endpoint();
    assert!(valid(&[]).platform.events_endpoint().expect("nothing is configured").is_none());
    assert_eq!(endpoint(strong).expect("a usable endpoint").map(|endpoint| endpoint.url), Some(url.1.to_owned()));
    for weak in ["whsec_AAAA", "secret", &strong["whsec_".len()..]] {
        assert!(endpoint(weak).is_err(), "{weak}");
    }

    names_a_problem(&[url], "Platform:Events:SecretFile");
    names_a_problem(&[("Platform:Events:Secret", strong)], "Platform:Events:Url is required");
    let both = [url, ("Platform:Events:Secret", strong), ("Platform:Events:SecretFile", "/run/secrets/events")];
    names_a_problem(&both, "either Platform:Events:Secret or");
    let unreadable = valid(&[url, ("Platform:Events:SecretFile", "/nowhere/events")]).platform.events_endpoint();
    assert!(unreadable.err().is_some_and(|problem| problem.contains("/nowhere/events")));
}

#[test]
fn the_spam_filter_needs_an_address_and_a_sensible_time_limit() {
    let url = ("SpamFilter:Rspamd:Url", "http://rspamd:11333/");
    let filter = valid(&[url]).spam_filter;
    assert_eq!(filter.check_url().map(String::from).as_deref(), Some("http://rspamd:11333/checkv2"));
    assert_eq!((filter.learn_url(), filter.timeout), (None, Duration::from_secs(5)));
    assert_eq!(valid(&[]).spam_filter.check_url(), None);
    let below_a_path = valid(&[("SpamFilter:Rspamd:Url", "https://filter.example.com/rspamd")]).spam_filter;
    let check_url = below_a_path.check_url().map(String::from);
    assert_eq!(check_url.as_deref(), Some("https://filter.example.com/rspamd/checkv2"));

    for (key, value) in [
        ("SpamFilter:Rspamd:LearnUrl", "http://rspamd:11334"),
        ("SpamFilter:Rspamd:Password", "secret"),
        ("SpamFilter:Rspamd:PasswordFile", "/run/secrets/rspamd"),
    ] {
        names_a_problem(&[(key, value)], "SpamFilter:Rspamd:Url is required");
    }

    for address in ["rspamd:11333", "ftp://rspamd", "http://user@rspamd", "http://rspamd/?x=1", "http://rspamd/#x"] {
        names_a_problem(&[("SpamFilter:Rspamd:Url", address)], "SpamFilter:Rspamd:Url must be");
        names_a_problem(&[url, ("SpamFilter:Rspamd:LearnUrl", address)], "SpamFilter:Rspamd:LearnUrl must be");
    }

    let both = [url, ("SpamFilter:Rspamd:Password", "a"), ("SpamFilter:Rspamd:PasswordFile", "/run/secrets/rspamd")];
    names_a_problem(&both, "either SpamFilter:Rspamd:Password or");
    for timeout in ["00:00:00", "00:01:01"] {
        names_a_problem(&[url, ("SpamFilter:Rspamd:Timeout", timeout)], "SpamFilter:Rspamd:Timeout");
    }
}

#[test]
fn signing_in_through_another_service_needs_a_client_and_the_address_of_this_server() {
    let issuer = ("Oidc:Issuer", "https://id.example.com");
    let enough = [issuer, ("Oidc:ClientId", "mail"), ("Dashboard:PublicUrl", "https://Mail.Example.com:8443/")];
    let settings = valid(&enough);
    assert!(settings.oidc.is_enabled() && !valid(&[]).oidc.is_enabled());
    assert_eq!(settings.dashboard.public_origin().as_deref(), Some("https://mail.example.com:8443"));
    assert_eq!((settings.oidc.provider.as_str(), settings.oidc.display_name.as_str()), ("oidc", "single sign-on"));

    names_a_problem(&enough[..2], "Dashboard:PublicUrl is required");
    names_a_problem(&[enough[0], enough[2]], "Oidc:ClientId is required");
    names_a_problem(&[("Oidc:ClientId", "mail")], "Oidc:Issuer is required");
    names_a_problem(&[("Oidc:ClientSecretFile", "/run/secrets/oidc")], "Oidc:Issuer is required");
    let with = |more: &[(&'static str, &'static str)]| [&enough[..], more].concat();
    names_a_problem(&with(&[("Oidc:Provider", "Acme ID")]), "Oidc:Provider must be");
    let both = [("Oidc:ClientSecret", "a"), ("Oidc:ClientSecretFile", "/run/secrets/oidc")];
    names_a_problem(&with(&both), "either Oidc:ClientSecret or");
}

#[test]
fn old_mail_can_be_imported_from_public_servers_by_default() {
    let import = valid(&[]).import;
    assert!(import.enabled && import.allowed_networks.is_empty());
    assert_eq!((import.max_concurrent, import.microsoft.tenant.as_str()), (2, "common"));
    assert!(import.microsoft.client_id.is_none());
    names_a_problem(&[("Import:MaxConcurrent", "0")], "Import:MaxConcurrent must be between");
}

#[test]
fn importing_from_microsoft_needs_an_app_its_secret_and_the_address_of_this_server() {
    let client = ("Import:Microsoft:ClientId", "6731de76-14a6-49ae-97bc-6eba6914391e");
    let secret = ("Import:Microsoft:ClientSecret", "a");
    let file = ("Import:Microsoft:ClientSecretFile", "/run/secrets/microsoft");
    let here = ("Dashboard:PublicUrl", "https://mail.example.com");
    valid(&[client, secret, here]);
    valid(&[client, file, here]);
    names_a_problem(&[secret], "Import:Microsoft:ClientId is required");
    names_a_problem(&[client, here], "either Import:Microsoft:ClientSecret or");
    names_a_problem(&[client, secret, file, here], "either Import:Microsoft:ClientSecret or");
    names_a_problem(&[client, secret], "Dashboard:PublicUrl is required");
}

#[test]
fn a_gateway_needs_receiving_the_address_of_this_server_and_a_full_host_name() {
    let gateway = valid(&[]).gateway;
    assert!(!gateway.enabled);
    assert_eq!((gateway.max_servers_per_person, gateway.daily_send_limit), (5, 100));
    let limits = (gateway.max_held_megabytes, gateway.max_offline_days, gateway.max_held_days);
    assert_eq!(limits, (1024, 3, 30));

    let enough = [
        ("Gateway:Enabled", "true"),
        ("Inbound:Enabled", "true"),
        ("Dashboard:PublicUrl", "https://mail.example.com"),
        ("Hostname", "mail.example.com"),
    ];
    assert!(valid(&enough).gateway.enabled);
    for (key, value, problem) in [
        ("Inbound:Enabled", "false", "Inbound:Enabled must be true"),
        ("Dashboard:PublicUrl", "", "Dashboard:PublicUrl is required"),
        ("Hostname", "mail", "MailClients:Hostname or Hostname"),
    ] {
        let mut values = enough;
        values.iter_mut().filter(|(changed, _)| *changed == key).for_each(|changed| changed.1 = value);
        names_a_problem(&values, problem);
    }
}

#[test]
fn a_value_of_the_wrong_type_is_reported_without_repeating_it() {
    for (key, value) in [
        ("Smtp:MaxRecipients", "wrong"),
        ("Tls:PollInterval", "wrong"),
        ("Acme:Enabled", "wrong"),
        ("Queue:MaxLifetimeDays", "1.5"),
        ("Api:CookieSecure", "wrong"),
    ] {
        let problems = problems(&[(key, value)]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with(&format!("{key} must be ")), "{problems:?}");
        assert!(!problems[0].contains(value), "{problems:?}");
    }
}

#[test]
fn settings_that_do_not_fit_together_are_reported() {
    names_a_problem(&[("Storage:Backend", "Postgres")], "RuntimeConnectionString");
    names_a_problem(&[("Smtp:Listeners:alternate:Port", "5587")], "same port");
    names_a_problem(&[("Smtp:Listeners:submission:Mode", "Plain")], "nobody could ever authenticate");
    names_a_problem(&[("Imap:Port", "4465")], "the listener 'submissions' use the same port");
    names_a_problem(&[("Imap:Port", "8443")], "the dashboard use the same port");
    valid(&[("Imap:Port", "4465"), ("Imap:Enabled", "false")]);
    valid(&[("Imap:Port", "2587")]);
    names_a_problem(&[("Queue:MaxLifetime", "10.00:00:00")], "shorter than Content:RetentionDays");
    names_a_problem(&[("Inbound:RetentionDays", "9"), ("Inbound:MaxRetentionDays", "8")], "Inbound:RetentionDays");
    names_a_problem(&[("Delivery:Relay:User", "u")], "Delivery:Relay:Address");
    names_a_problem(&[("Delivery:Relay:Address", "relay.example:587"), ("Delivery:Relay:User", "u")], "go together");
    names_a_problem(&[("Hostname", "mail"), ("Domains:MtaStsMode", "Enforce")], "fully qualified Hostname");
    valid(&[("Queue:MaxLifetime", "10.00:00:00"), ("History:Mode", "StatsOnly")]);
}

#[test]
fn a_relay_login_never_travels_in_clear_text() {
    let relay = [
        ("Delivery:Relay:Address", "relay.example:587"),
        ("Delivery:Relay:User", "u"),
        ("Delivery:Relay:Password", "p"),
    ];
    valid(&relay);
    names_a_problem(&[relay.as_slice(), &[("Delivery:Relay:TlsMode", "none")]].concat(), "clear text");
}

#[test]
fn receiving_mail_needs_room_for_the_largest_message() {
    valid(&[("Inbound:Enabled", "true")]);
    valid(&[("Smtp:MaxInFlightBytes", "1048576")]);
    names_a_problem(&[("Inbound:Enabled", "true"), ("Smtp:MaxInFlightBytes", "1048576")], "Inbound:MaxInFlightBytes");
    names_a_problem(&[("Inbound:Enabled", "true"), ("Smtp:MaxInFlightBytes", "1")], "Smtp:MaxInFlightBytes");
    names_a_problem(
        &[("Inbound:Enabled", "true"), ("Inbound:MaxInFlightBytesPerRemote", "1000")],
        "Inbound:MaxInFlightBytesPerRemote",
    );
}

#[test]
fn the_queue_lifetime_may_be_given_in_days_and_the_time_span_wins() {
    for (values, days) in [
        (vec![("Queue:MaxLifetimeDays", "3")], 3),
        (vec![("Queue:MaxLifetime", "2.00:00:00")], 2),
        (vec![("Queue:MaxLifetime", "2.00:00:00"), ("Queue:MaxLifetimeDays", "3")], 2),
    ] {
        assert_eq!(valid(&values).storage.queue.max_lifetime, DAY * days);
    }

    names_a_problem(&[("Queue:MaxLifetimeDays", "0")], "must be positive");
}

#[test]
fn a_tenant_may_use_a_share_of_the_delivery_workers() {
    let share_of = |values: &[(&str, &str)]| valid(values).delivery.max_tenant_share;
    assert_eq!(share_of(&[]), 75);
    assert_eq!(share_of(&[("Delivery:MaxTenantShare", "100")]), 100);
    for refused in ["0", "101"] {
        names_a_problem(&[("Delivery:MaxTenantShare", refused)], "Delivery:MaxTenantShare must be between 1 and 100");
    }
}

#[test]
fn a_lease_is_longer_than_the_call_it_covers() {
    let calls_up_to_two_minutes = ("Webhooks:Timeout", "00:02:00");
    let longer = "00:02:01";
    names_a_problem(&[calls_up_to_two_minutes, ("Inbound:Action:Lease", longer)], "Webhooks:Lease must be longer");
    names_a_problem(&[calls_up_to_two_minutes, ("Webhooks:Lease", longer)], "Inbound:Action:Lease must be longer");
    valid(&[calls_up_to_two_minutes, ("Webhooks:Lease", longer), ("Inbound:Action:Lease", longer)]);
}

#[test]
fn bounce_keys_rotate_every_90_days_unless_told_otherwise() {
    let days = |values: &[(&str, &str)]| valid(values).secrets.bounce_key_rotation_days;
    assert_eq!(days(&[("Secrets:VerpKeyRotationDays", "0")]), 0);
    assert_eq!(days(&[("Secrets:VerpKeyRotationDays", "30"), ("Inbound:Srs:MaxAgeDays", "200")]), 30);
    assert_eq!(days(&[("Inbound:Srs:MaxAgeDays", "500")]), 90);
    for (rotation, srs_age) in [("7", "21"), ("14", "180"), ("15", "200")] {
        valid(&[("Secrets:VerpKeyRotationDays", rotation), ("Inbound:Srs:MaxAgeDays", srs_age)]);
    }

    for (rotation, srs_age, part) in [
        ("6", "21", "between 7 and 365"),
        ("366", "21", "between 7 and 365"),
        ("-1", "21", "Secrets:VerpKeyRotationDays"),
        ("7", "200", "too short for Inbound:Srs:MaxAgeDays (200)"),
        ("15", "215", "too short for Inbound:Srs:MaxAgeDays (215)"),
        ("14", "500", "too short for Inbound:Srs:MaxAgeDays (500)"),
    ] {
        names_a_problem(&[("Secrets:VerpKeyRotationDays", rotation), ("Inbound:Srs:MaxAgeDays", srs_age)], part);
    }
}

#[test]
fn api_settings_are_read() {
    let api = valid(&[]).api;
    assert_eq!((api.max_body_size, api.max_send_body_size), (1 << 20, 40 << 20));
    assert_eq!((api.session_lifetime, api.session_idle_timeout), (Duration::from_hours(12), Duration::from_hours(2)));
    assert_eq!(api.remembered_session_lifetime, Duration::from_hours(30 * 24));
    assert_eq!((api.cookie_security, api.max_domains_per_tenant), (CookieSecurity::Auto, 200));
    assert!(api.metrics_networks.iter().any(|network| network.contains([10, 1, 2, 3].into())));
    assert!(!api.metrics_networks.iter().any(|network| network.contains([203, 0, 113, 1].into())));

    let api = valid(&[
        ("Api:MaxBodyBytes", "2097152"),
        ("Api:MaxSendBodyBytes", "10485760"),
        ("Api:MaxInFlightSendBytes", "104857600"),
        ("Api:MaxAttachments", "5"),
        ("Api:MaxCustomHeaders", "7"),
        ("Api:MaxTags", "3"),
        ("Api:SessionLifetime", "08:00:00"),
        ("Api:SessionIdleTimeout", "00:30:00"),
        ("Api:RememberedSessionLifetime", "7.00:00:00"),
        ("Api:CookieSecure", "Always"),
        ("Api:MaxDomainsPerTenant", "20"),
        ("Api:MaxApiKeysPerTenant", "21"),
        ("Api:MaxSmtpCredentialsPerTenant", "22"),
        ("Api:MaxWebhooksPerTenant", "23"),
        ("Api:MaxStatsRows", "1000"),
        ("Api:MaxMailboxesPerTenant", "24"),
        ("Api:AdminKeyAllowedNetworks", "10.42.0.0/16"),
        ("Api:AdminKeyPort", "8099"),
        ("Api:MetricsAllowedNetworks", "203.0.113.0/24, 2001:db8::/32"),
        ("Api:SpfInclude", "spf.mail.example.org"),
        ("Api:EmbedOrigins", "https://shop.example.com"),
    ])
    .api;
    assert_eq!((api.max_body_size, api.max_send_body_size, api.max_send_memory), (2 << 20, 10 << 20, 100 << 20));
    assert_eq!((api.max_attachments, api.max_custom_headers, api.max_tags), (5, 7, 3));
    assert_eq!(api.session_lifetime, Duration::from_hours(8));
    assert_eq!(api.session_idle_timeout, Duration::from_mins(30));
    assert_eq!(api.remembered_session_lifetime, Duration::from_hours(7 * 24));
    assert_eq!(api.cookie_security, CookieSecurity::Always);
    assert_eq!((api.max_domains_per_tenant, api.max_api_keys_per_tenant), (20, 21));
    assert_eq!((api.max_smtp_credentials_per_tenant, api.max_webhooks_per_tenant), (22, 23));
    assert_eq!((api.max_statistics_rows, api.max_mailboxes_per_tenant), (1000, 24));
    assert_eq!((api.admin_key_networks.len(), api.admin_key_port), (1, Some(8099)));
    assert_eq!(api.metrics_networks.len(), 2);
    assert_eq!(api.spf_include.as_deref(), Some("spf.mail.example.org"));
    assert_eq!(api.embed_origins, ["https://shop.example.com"]);
}

#[test]
fn a_page_that_may_embed_the_mail_is_named_by_its_origin() {
    for refused in ["shop.example.com", "https://shop.example.com/", "http://shop.example.com", "*"] {
        names_a_problem(&[("Api:EmbedOrigins", refused)], "Api:EmbedOrigins must list addresses of pages");
    }

    assert_eq!(valid(&[("Api:EmbedOrigins", "http://localhost:3000")]).api.embed_origins.len(), 1);
}

#[test]
fn nobody_is_a_trusted_proxy_until_the_settings_say_so() {
    assert!(valid(&[]).dashboard.trusted_proxies.is_empty());
    let settings = valid(&[("Dashboard:TrustedProxies", "10.42.0.0/16, fd00::/8")]);
    assert_eq!(settings.dashboard.trusted_proxies.len(), 2);
}

#[test]
fn webhook_settings_are_read_and_a_schedule_replaces_the_default_one() {
    let default = valid(&[]).webhooks;
    assert!(!default.allows_http);
    assert!(default.dispatcher.retry_delays.len() > 2);
    let webhooks = valid(&[
        ("Webhooks:Timeout", "00:00:20"),
        ("Webhooks:AllowHttp", "true"),
        ("Webhooks:UserAgent", "Hooks/2"),
        ("Webhooks:RetrySchedule:0", "00:00:01"),
        ("Webhooks:RetrySchedule:1", "00:10:00"),
    ])
    .webhooks;
    assert_eq!(webhooks.sender.timeout, Duration::from_secs(20));
    assert_eq!(webhooks.sender.user_agent, "Hooks/2");
    assert!(webhooks.allows_http);
    assert_eq!(webhooks.dispatcher.retry_delays, [Duration::from_secs(1), Duration::from_mins(10)]);
}

#[test]
fn observability_settings_are_read() {
    let default = valid(&[]).observability;
    assert_eq!((default.otlp_endpoint, default.trace_sample_ratio), (None, 0.1));
    assert_eq!(default.queue_sample_interval, Some(Duration::from_secs(15)));
    let settings = valid(&[
        ("Observability:OtlpEndpoint", "http://collector:4318"),
        ("Observability:OtlpProtocol", "httpprotobuf"),
        ("Observability:TraceSampleRatio", "1"),
        ("Observability:MetricsEndpointEnabled", "false"),
        ("Observability:QueueSampleSeconds", "0"),
    ])
    .observability;
    assert_eq!(settings.otlp_endpoint.as_deref(), Some("http://collector:4318"));
    assert_eq!(settings.otlp_transport, eggmail_observability::OtlpTransport::HttpProtobuf);
    assert_eq!(settings.queue_sample_interval, None);
    assert!(!settings.metrics_endpoint_enabled);
}

fn with_acme<'v>(values: &[(&'v str, &'v str)]) -> Vec<(&'v str, &'v str)> {
    let mut all = BTreeMap::from([("Acme:Enabled", "true"), ("Acme:Domains", "mx.example.org")]);
    all.extend(values.iter().copied());
    all.into_iter().filter(|(_, value)| !value.is_empty()).collect()
}

#[test]
fn certificate_orders_that_cannot_work_are_reported_at_the_start() {
    for (values, part) in [
        (vec![("Acme:Challenge", "Dns01")], "Acme:CloudflareApiToken"),
        (vec![("Acme:CloudflareApiToken", "t"), ("Acme:DnsProvider", "Route53")], "Acme:DnsProvider"),
        (vec![("Acme:DirectoryUrl", "not a url")], "Acme:DirectoryUrl"),
        (vec![("Acme:Directory", "LetsEncryptish")], "Acme:Directory"),
        (vec![("Acme:EabKeyId", "kid")], "Acme:EabKeyId"),
        (vec![("Acme:EabHmacKey", "a2V5")], "Acme:EabKeyId"),
        (vec![("Acme:Http01ListenPort", "0")], "Acme:Http01ListenPort"),
        (vec![("Acme:Http01ListenPort", "70000")], "Acme:Http01ListenPort"),
        (vec![("Acme:Http01BindAddress", "localhost")], "Acme:Http01BindAddress"),
        (vec![("Acme:Http01ListenPort", "8080")], "Dashboard:HttpPort"),
        (vec![("Acme:Http01ListenPort", "5587")], "SMTP listener"),
        (vec![("Acme:Http01ListenPort", "4993")], "Imap:Port"),
        (vec![("Acme:Domains", "*.example.org")], "wildcard"),
        (
            vec![("Acme:Domains", "*.example.org"), ("Acme:Challenge", "Http01"), ("Acme:CloudflareApiToken", "t")],
            "wildcard",
        ),
        (vec![("Acme:Domains", "localhost")], "Acme:Domains"),
        (vec![("Acme:Domains", "192.0.2.1")], "IP address"),
        (vec![("Acme:Domains", ""), ("Hostname", "myserver")], "not a public host name"),
        (vec![("Acme:DirectoryUrl", "https://user:secret@ca.example/dir")], "must not contain credentials"),
        (vec![("Acme:Directory", "https://ca.example/dir?token=abc")], "must not contain credentials"),
        (vec![("Acme:Directory", "https://ca.example/dir#frag")], "must not contain credentials"),
        (vec![("Acme:RenewAtRemainingFraction", "1.5")], "Acme:RenewAtRemainingFraction"),
        (vec![("Acme:CheckInterval", "00:00:00")], "Acme:CheckInterval"),
    ] {
        names_a_problem(&with_acme(&values), part);
    }

    valid(&[("Acme:DnsProvider", "Route53"), ("Acme:RenewAtRemainingFraction", "7")]);
}

#[test]
fn a_host_name_is_enough_to_order_a_certificate() {
    let acme =
        valid(&[("Acme:Enabled", "true"), ("Hostname", "Mail.Example.com"), ("Acme:Email", "you@example.com")]).acme;
    assert_eq!(acme.domains, ["Mail.Example.com"]);
    assert_eq!(acme.challenge, AcmeChallenge::Auto);
    assert!(acme.uses_http() && !acme.uses_dns());
    assert_eq!((acme.http_port, acme.http_address.to_string()), (80, "::".to_owned()));
    assert_eq!(acme.authority_url().as_deref(), Some(LETS_ENCRYPT_URL));
}

#[test]
fn a_dns_token_selects_the_dns_challenge_unless_http_is_asked_for() {
    for (values, uses_dns) in [
        (vec![("Acme:CloudflareApiToken", "t")], true),
        (vec![("Acme:CloudflareApiTokenFile", "/run/secrets/cf")], true),
        (vec![("Acme:CloudflareApiToken", "t"), ("Acme:Challenge", "Http01")], false),
        (vec![("Acme:CloudflareApiToken", "t"), ("Acme:Challenge", "dns01")], true),
        (vec![], false),
    ] {
        assert_eq!(valid(&with_acme(&values)).acme.uses_dns(), uses_dns, "{values:?}");
    }

    let wildcard = [
        ("Acme:Domains", "*.example.org, example.org"),
        ("Acme:CloudflareApiToken", "t"),
        ("Acme:Http01ListenPort", "8080"),
    ];
    assert_eq!(valid(&with_acme(&wildcard)).acme.domains, ["*.example.org", "example.org"]);
}

#[test]
fn a_certificate_authority_is_given_by_name_or_by_url() {
    for (values, expected) in [
        (vec![("Acme:Directory", "LetsEncrypt")], "https://acme-v02.api.letsencrypt.org/directory"),
        (vec![("Acme:Directory", "LetsEncryptStaging")], "https://acme-staging-v02.api.letsencrypt.org/directory"),
        (vec![("Acme:Directory", "ZeroSsl")], "https://acme.zerossl.com/v2/DV90"),
        (vec![("Acme:Directory", "https://pebble.test:14000/dir")], "https://pebble.test:14000/dir"),
        (vec![("Acme:DirectoryUrl", "https://other.example/dir")], "https://other.example/dir"),
        (
            vec![("Acme:Directory", "ZeroSsl"), ("Acme:DirectoryUrl", "https://other.example/dir")],
            "https://acme.zerossl.com/v2/DV90",
        ),
    ] {
        assert_eq!(valid(&with_acme(&values)).acme.authority_url().as_deref(), Some(expected));
    }
}

#[test]
fn an_external_account_and_the_challenge_listener_are_read() {
    let acme = valid(&with_acme(&[
        ("Acme:Directory", "ZeroSsl"),
        ("Acme:EabKeyId", "kid-9"),
        ("Acme:EabHmacKeyFile", "/run/secrets/eab"),
        ("Acme:Http01ListenPort", "8081"),
        ("Acme:Http01BindAddress", "0.0.0.0"),
        ("Acme:Challenge", "Http01"),
    ]))
    .acme;
    assert_eq!(acme.external_account_id.as_deref(), Some("kid-9"));
    assert_eq!(acme.external_account_key_file.as_deref(), Some("/run/secrets/eab".as_ref()));
    assert_eq!((acme.http_port, acme.http_address.to_string()), (8081, "0.0.0.0".to_owned()));
    assert_eq!(acme.challenge, AcmeChallenge::Http01);
}

#[test]
fn a_setting_that_does_not_exist_stops_the_start() {
    for key in
        ["Smtp:MaxRecipient", "Smpt:MaxRecipients", "Smtp:Listeners:submission:Prot", "Verbose", "SwitchTarget:X:Y"]
    {
        names_a_problem(&[(key, "1")], key);
    }

    valid(&[
        ("smtp:maxrecipients", "5"),
        ("SwitchTarget:Connections:pg", "Host=db"),
        ("SwitchTarget:Storage:Postgres:MaxPoolSize", "4"),
        ("SwitchSource:Sqlite:DataDirectory", "/old"),
        ("Api:MetricsAllowedNetworks:0", "10.0.0.0/8"),
    ]);
}

#[test]
fn a_key_of_the_deployment_is_locked() {
    let loaded: LoadedSettings = loaded(&[("History:Mode", "StatsOnly"), ("Sqlite:SyncMode", "Normal")]);
    assert!(loaded.is_locked("History:Mode") && loaded.is_locked("sqlite:syncmode"));
    assert!(!loaded.is_locked("Queue:MaxLifetime"));
}

#[test]
fn viruses_are_looked_for_when_a_scanner_is_named() {
    assert!(valid(&[]).virus_scan.host_and_port().is_none());
    let settings = valid(&[("VirusScan:ClamAv:Address", "clamav:3311")]).virus_scan;
    assert_eq!(settings.host_and_port(), Some(("clamav".to_owned(), 3311)));
    assert_eq!(settings.timeout, Duration::from_secs(30));
    assert_eq!(
        (settings.infected_mail, settings.when_unavailable),
        (InfectedMailRule::Hold, WhenUnavailable::TryLater)
    );
    for (address, expected) in [("scanner", ("scanner", 3310)), ("[::1]:3310", ("::1", 3310))] {
        let settings = valid(&[("VirusScan:ClamAv:Address", address)]).virus_scan;
        assert_eq!(settings.host_and_port(), Some((expected.0.to_owned(), expected.1)), "{address}");
    }
}

#[test]
fn balancers_and_reports_are_off_until_the_settings_say_so() {
    let settings = valid(&[]);
    assert!(settings.smtp.trusted_proxies.is_empty() && settings.imap.trusted_proxies.is_empty());
    assert!(!settings.inbound.sends_dmarc_reports && !settings.api.administrators_need_second_factor);
    let settings = valid(&[("Smtp:TrustedProxies", "10.0.0.0/8, fd00::/8"), ("Imap:TrustedProxies", "10.0.0.5")]);
    assert_eq!((settings.smtp.trusted_proxies.len(), settings.imap.trusted_proxies.len()), (2, 1));
}
