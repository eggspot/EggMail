use std::sync::LazyLock;
use std::time::Duration;

use eggmail_dkim::SigningKey;
use eggmail_server::domains::mta_sts_policy::{self, MtaStsPolicy, PolicyMode};
use eggmail_server::domains::names::{normalize_policy_mx, usable_host_name};
use eggmail_server::domains::records::{ExpectedRecord, PublishedDkimKey, RecordOptions, RecordPurpose, RecordValue};
use eggmail_server::domains::zone_file;
use eggmail_server::settings::domains::DmarcPolicy;
use eggmail_server::settings::mail_clients::MailServers;

use crate::settings_rig::{names_a_problem, problems, valid};
use crate::stores::{DAY, HOUR};

pub(crate) const DOMAIN: &str = "example.com";
pub(crate) const SERVER: &str = "mta.mail.test";
pub(crate) const SENDING_ADDRESS: &str = "192.0.2.10";
pub(crate) const BOUNCE_DOMAIN: &str = "bounces.mail.test";

static PUBLIC_KEY: LazyLock<String> = LazyLock::new(new_public_key);

pub(crate) fn new_public_key() -> String {
    let key = SigningKey::generate().expect("a key is generated");
    key.public_key_base64().expect("the public key can be written")
}

pub(crate) fn policy(mode: PolicyMode) -> MtaStsPolicy {
    MtaStsPolicy { mode, mx_hosts: vec![SERVER.to_owned()], max_age: 7 * DAY }
}

pub(crate) fn options_of_server() -> RecordOptions {
    RecordOptions {
        bounce_domain: Some(BOUNCE_DOMAIN.to_owned()),
        server: Some(SERVER.to_owned()),
        ..RecordOptions::default()
    }
}

pub(crate) fn full_options() -> RecordOptions {
    RecordOptions {
        sending_address: Some(SENDING_ADDRESS.parse().expect("an address")),
        served_policy: Some(policy(PolicyMode::Testing)),
        ..options_of_server()
    }
}

pub(crate) fn plan_of(options: &RecordOptions, domain: &str) -> Vec<ExpectedRecord> {
    plan_with_inbound(options, domain, false)
}

fn plan_with_inbound(options: &RecordOptions, domain: &str, receives_mail: bool) -> Vec<ExpectedRecord> {
    let key = PublishedDkimKey {
        selector: "egg202610".to_owned(),
        public_key_base64: PUBLIC_KEY.clone(),
        companion_key_base64: None,
    };
    options.plan(domain, &[key], receives_mail)
}

pub(crate) fn full_plan() -> Vec<ExpectedRecord> {
    plan_of(&full_options(), DOMAIN)
}

pub(crate) fn record_of(plan: &[ExpectedRecord], purpose: RecordPurpose) -> &ExpectedRecord {
    let mut found = plan.iter().filter(|record| record.purpose == purpose);
    let record = found.next().unwrap_or_else(|| panic!("{purpose:?} is planned"));
    assert!(found.next().is_none(), "{purpose:?} is planned once");
    record
}

pub(crate) fn inbound_mx() -> ExpectedRecord {
    let plan = plan_with_inbound(&full_options(), DOMAIN, true);
    record_of(&plan, RecordPurpose::InboundMx).clone()
}

pub(crate) fn plan_for_mail_apps() -> Vec<ExpectedRecord> {
    let servers = MailServers { host: SERVER.to_owned(), imap_port: Some(993), submission_port: 465 };
    let options = RecordOptions { mail_servers: Some(servers), ..full_options() };
    plan_with_inbound(&options, DOMAIN, true)
}

fn purposes(plan: &[ExpectedRecord]) -> Vec<RecordPurpose> {
    plan.iter().map(|record| record.purpose).collect()
}

#[test]
fn the_plan_covers_sending_reports_policy_bounces_and_reverse_dns() {
    let plan = full_plan();
    let expected = [
        (RecordPurpose::ReturnPath, "CNAME", "bounce.example.com", "bounces.mail.test"),
        (RecordPurpose::Spf, "TXT", "example.com", "v=spf1 ip4:192.0.2.10 ~all"),
        (RecordPurpose::Dmarc, "TXT", "_dmarc.example.com", "v=DMARC1; p=none; rua=mailto:dmarc@example.com"),
        (RecordPurpose::TlsRpt, "TXT", "_smtp._tls.example.com", "v=TLSRPTv1; rua=mailto:tls-rpt@example.com"),
        (RecordPurpose::MtaSts, "TXT", "_mta-sts.example.com", &format!("v=STSv1; id={}", policy_id())),
        (RecordPurpose::MtaStsHost, "CNAME", "mta-sts.example.com", "mta.mail.test"),
        (RecordPurpose::BounceMx, "MX", "bounces.mail.test", "10 mta.mail.test"),
        (RecordPurpose::ReverseDns, "PTR", "10.2.0.192.in-addr.arpa", "mta.mail.test"),
    ];

    let dkim = &plan[0];
    assert_eq!((dkim.purpose, dkim.host.as_str()), (RecordPurpose::Dkim, "egg202610._domainkey.example.com"));
    assert_eq!(dkim.value, RecordValue::Txt(format!("v=DKIM1; k=rsa; p={}", *PUBLIC_KEY)));
    let described: Vec<_> = plan[1..].iter().map(|record| (record, record.value.to_string())).collect();
    let described: Vec<_> = described
        .iter()
        .map(|(record, value)| (record.purpose, record.value.type_name(), record.host.as_str(), value.as_str()))
        .collect();
    assert_eq!(described, expected);
    let required: Vec<_> = plan.iter().filter(|record| record.is_required).map(|record| record.purpose).collect();
    assert_eq!(required, [RecordPurpose::Dkim, RecordPurpose::ReturnPath]);
    assert!(plan.iter().all(|record| !record.note.is_empty()));
}

fn policy_id() -> String {
    policy(PolicyMode::Testing).id()
}

#[test]
fn domain_names_are_planned_in_lower_case_without_the_final_dot() {
    let plan = plan_of(&options_of_server(), "Example.COM.");
    assert_eq!(plan[0].host, "egg202610._domainkey.example.com");
    assert_eq!(record_of(&plan, RecordPurpose::ReturnPath).host, "bounce.example.com");
}

#[test]
fn without_a_bounce_domain_no_return_path_is_planned() {
    let plan = plan_of(&RecordOptions::default(), DOMAIN);
    assert_eq!(purposes(&plan), [RecordPurpose::Dkim, RecordPurpose::Dmarc]);
}

#[test]
fn policy_and_report_records_are_planned_only_while_a_policy_is_served() {
    let received = [RecordPurpose::TlsRpt, RecordPurpose::MtaSts, RecordPurpose::MtaStsHost];
    let without = purposes(&plan_of(&options_of_server(), DOMAIN));
    assert!(received.iter().all(|purpose| !without.contains(purpose)));
    assert!(without.contains(&RecordPurpose::BounceMx));

    for mode in [PolicyMode::None, PolicyMode::Testing, PolicyMode::Enforce] {
        let options = RecordOptions { served_policy: Some(policy(mode)), ..options_of_server() };
        let plan = plan_of(&options, DOMAIN);
        for purpose in [RecordPurpose::TlsRpt, RecordPurpose::MtaSts] {
            let note = &record_of(&plan, purpose).note;
            assert!(note.contains("only if this server receives the domain's mail"), "{mode:?} {purpose:?}: {note}");
        }
    }
}

#[test]
fn without_a_fully_qualified_host_name_nothing_that_leads_to_the_server_is_planned() {
    let options = RecordOptions {
        bounce_domain: Some(BOUNCE_DOMAIN.to_owned()),
        served_policy: Some(policy(PolicyMode::Enforce)),
        ..RecordOptions::default()
    };
    let expected = [RecordPurpose::Dkim, RecordPurpose::ReturnPath, RecordPurpose::Dmarc];
    assert_eq!(purposes(&plan_with_inbound(&options, DOMAIN, true)), expected);
}

#[test]
fn the_server_name_must_be_a_fully_qualified_host_name() {
    assert_eq!(usable_host_name(" MTA.Example.NET. ").as_deref(), Some("mta.example.net"));
    for name in ["localhost", "192.0.2.1", "a..b.example.com", "-x.example.com", "*.example.com", "x_y.example.com"] {
        assert_eq!(usable_host_name(name), None, "{name}");
    }
}

#[test]
fn spf_authorizes_the_include_and_the_sending_address_or_else_the_host_name() {
    let cases = [
        (Some("spf.mail.test"), None, None, Some("v=spf1 include:spf.mail.test ~all")),
        (Some("spf.mail.test"), Some("192.0.2.10"), None, Some("v=spf1 include:spf.mail.test ip4:192.0.2.10 ~all")),
        (Some("spf.mail.test"), None, Some(SERVER), Some("v=spf1 include:spf.mail.test ~all")),
        (None, Some("2001:db8::1"), Some(SERVER), Some("v=spf1 ip6:2001:db8::1 ~all")),
        (None, None, Some(SERVER), Some("v=spf1 a:mta.mail.test ~all")),
        (None, None, None, None),
    ];
    for (include, address, server, expected) in cases {
        let options = RecordOptions {
            spf_include: include.map(str::to_owned),
            sending_address: address.map(|address| address.parse().expect("an address")),
            server: server.map(str::to_owned),
            ..RecordOptions::default()
        };
        assert_eq!(options.spf_value().as_deref(), expected, "{include:?} {address:?} {server:?}");
    }
}

#[test]
fn reports_go_to_the_configured_addresses() {
    let dmarc = [
        (None, "v=DMARC1; p=quarantine; rua=mailto:dmarc@example.com"),
        (Some("reports@ops.test"), "v=DMARC1; p=quarantine; rua=mailto:reports@ops.test"),
        (Some("mailto:r@ops.test"), "v=DMARC1; p=quarantine; rua=mailto:r@ops.test"),
        (Some("dmarc-{domain}@ops.test"), "v=DMARC1; p=quarantine; rua=mailto:dmarc-example.com@ops.test"),
    ];
    for (address, expected) in dmarc {
        let options = RecordOptions {
            dmarc_policy: DmarcPolicy::Quarantine,
            dmarc_report_address: address.map(str::to_owned),
            ..RecordOptions::default()
        };
        assert_eq!(options.dmarc_value(DOMAIN), expected);
    }

    let tls = [
        (None, "v=TLSRPTv1; rua=mailto:tls-rpt@example.com"),
        (Some("tls@ops.test"), "v=TLSRPTv1; rua=mailto:tls@ops.test"),
        (Some("https://tls.ops.test/{domain}"), "v=TLSRPTv1; rua=https://tls.ops.test/example.com"),
    ];
    for (address, expected) in tls {
        let options = RecordOptions { tls_report_address: address.map(str::to_owned), ..RecordOptions::default() };
        assert_eq!(options.tls_report_value(DOMAIN), expected);
    }
}

#[test]
fn the_policy_names_its_mode_hosts_and_age() {
    let policies = [
        (policy(PolicyMode::Testing), "version: STSv1\r\nmode: testing\r\nmx: mta.mail.test\r\nmax_age: 604800\r\n"),
        (policy(PolicyMode::None), "version: STSv1\r\nmode: none\r\nmx: mta.mail.test\r\nmax_age: 604800\r\n"),
        (
            MtaStsPolicy {
                mode: PolicyMode::Enforce,
                mx_hosts: vec!["mx1.mail.test".to_owned(), "*.mx.mail.test".to_owned()],
                max_age: 2 * HOUR,
            },
            "version: STSv1\r\nmode: enforce\r\nmx: mx1.mail.test\r\nmx: *.mx.mail.test\r\nmax_age: 7200\r\n",
        ),
    ];
    for (policy, text) in policies {
        assert_eq!(policy.text(), text);
    }

    assert_eq!(mta_sts_policy::url_of("Example.COM."), "https://mta-sts.example.com/.well-known/mta-sts.txt");
}

#[test]
fn the_policy_id_changes_exactly_when_the_policy_does() {
    let testing = policy(PolicyMode::Testing);
    let id = testing.id();
    assert_eq!(id, policy(PolicyMode::Testing).id());
    assert!(id.len() == 16 && id.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')), "{id}");
    let others = [
        policy(PolicyMode::Enforce),
        policy(PolicyMode::None),
        MtaStsPolicy { max_age: DAY, ..testing.clone() },
        MtaStsPolicy { mx_hosts: vec!["other.mail.test".to_owned()], ..testing },
    ];
    for other in others {
        assert_ne!(other.id(), id, "{other:?}");
    }
}

#[test]
fn policy_hosts_are_fully_qualified_names_with_one_leading_wildcard_at_most() {
    let accepted = [
        ("mx.example.net", "mx.example.net"),
        ("MX.Example.NET", "mx.example.net"),
        ("*.example.net", "*.example.net"),
        ("*.mx.example.net", "*.mx.example.net"),
    ];
    for (entry, expected) in accepted {
        assert_eq!(normalize_policy_mx(entry).as_deref(), Some(expected), "{entry}");
    }

    let refused = [
        "mx.example.net.",
        "*.*.example.net",
        "*.",
        "*example.net",
        "mx",
        "192.0.2.1",
        "mx..example.net",
        "-mx.example.net",
        "mx_1.example.net",
        "a b.example.net",
        "",
    ];
    for entry in refused {
        assert_eq!(normalize_policy_mx(entry), None, "{entry}");
    }
}

#[test]
fn the_inbound_mx_is_advice_that_appears_only_while_the_domain_receives_mail() {
    assert!(!purposes(&full_plan()).contains(&RecordPurpose::InboundMx));
    let mx = inbound_mx();
    assert_eq!((mx.value.type_name(), mx.host.as_str()), ("MX", DOMAIN));
    assert_eq!(mx.value.to_string(), "10 mta.mail.test");
    assert!(!mx.is_required);
    assert_eq!(mx.purpose.api_name(), "inbound_mx");
    for part in ["A or AAAA", "port 25", "MTA-STS"] {
        assert!(mx.note.contains(part), "{part}: {}", mx.note);
    }
}

#[test]
fn mail_apps_are_led_here_only_while_the_domain_receives_mail() {
    let plan = plan_for_mail_apps();
    let services = [
        (RecordPurpose::ImapService, "imaps_srv", "_imaps._tcp.example.com", "0 1 993 mta.mail.test"),
        (RecordPurpose::SubmissionService, "submissions_srv", "_submissions._tcp.example.com", "0 1 465 mta.mail.test"),
    ];
    for (purpose, name, host, value) in services {
        let record = record_of(&plan, purpose);
        assert_eq!((record.host.as_str(), record.value.to_string().as_str()), (host, value));
        assert_eq!((purpose.api_name(), record.value.type_name(), record.is_required), (name, "SRV", false));
        let comment = format!("; {host}. 3600 IN SRV {value}.");
        assert!(zone_file::render(DOMAIN, &plan).lines().any(|line| line == comment), "{comment}");
    }

    let servers = |imap_port| MailServers { host: SERVER.to_owned(), imap_port, submission_port: 465 };
    let without_imap = RecordOptions { mail_servers: Some(servers(None)), ..full_options() };
    let planned = purposes(&plan_with_inbound(&without_imap, DOMAIN, true));
    assert!(!planned.contains(&RecordPurpose::ImapService) && planned.contains(&RecordPurpose::SubmissionService));
    let with_imap = RecordOptions { mail_servers: Some(servers(Some(993))), ..full_options() };
    let planned = purposes(&plan_with_inbound(&with_imap, DOMAIN, false));
    assert!(!planned.contains(&RecordPurpose::ImapService) && !planned.contains(&RecordPurpose::SubmissionService));
}

#[test]
fn the_zone_file_has_every_record_with_fully_qualified_names() {
    let plan = full_plan();
    let zone = zone_file::render(DOMAIN, &plan);
    assert!(zone.starts_with("; DNS records for example.com\n"));
    let lines = [
        "\nbounce.example.com. 3600 IN CNAME bounces.mail.test.\n",
        "\nmta-sts.example.com. 3600 IN CNAME mta.mail.test.\n",
        "\n_smtp._tls.example.com. 3600 IN TXT \"v=TLSRPTv1; rua=mailto:tls-rpt@example.com\"\n",
        "\n; MX bounces.mail.test -> 10 mta.mail.test (published once by whoever runs EggMail, not in this zone)\n",
        "\n; PTR 10.2.0.192.in-addr.arpa -> mta.mail.test\n",
        "\n; DKIM (required):",
        "\n; SPF (recommended):",
    ];
    for line in lines {
        assert!(zone.contains(line), "{line} is not in {zone}");
    }

    assert!(!zone.contains("IN MX"));
}

#[test]
fn a_long_text_is_split_into_strings_that_dns_can_carry() {
    let plan = full_plan();
    let zone = zone_file::render(DOMAIN, &plan);
    let start = "egg202610._domainkey.example.com. 3600 IN TXT ";
    let strings = zone.lines().find_map(|line| line.strip_prefix(start)).expect("the DKIM record is a line");
    let strings: Vec<_> = strings.split("\" \"").map(|string| string.trim_matches('"')).collect();
    assert!(strings.len() >= 2);
    assert!(strings.iter().all(|string| string.len() <= 255));
    assert_eq!(strings.concat(), record_of(&plan, RecordPurpose::Dkim).value.to_string());
}

#[test]
fn records_that_may_exist_already_are_comments_so_an_import_cannot_make_a_second_one() {
    let zone = zone_file::render(DOMAIN, &plan_with_inbound(&full_options(), DOMAIN, true));
    let comments = [
        "; example.com. 3600 IN TXT \"v=spf1 ip4:192.0.2.10 ~all\"",
        "; _dmarc.example.com. 3600 IN TXT \"v=DMARC1; p=none; rua=mailto:dmarc@example.com\"",
        "; example.com. 3600 IN MX 10 mta.mail.test.",
    ];
    for comment in comments {
        assert!(zone.lines().any(|line| line == comment), "{comment} is not in {zone}");
    }

    let is_live = |line: &str| line.starts_with("example.com. ") || line.starts_with("_dmarc.example.com. ");
    assert!(!zone.lines().any(is_live), "{zone}");
    assert!(zone.contains("two SPF records break SPF"));
    assert!(zone.contains("; Inbound MX (recommended)"));
    assert!(zone_file::belongs_in_zone(&inbound_mx(), DOMAIN));
}

#[test]
fn the_zone_file_says_why_no_spf_record_is_suggested() {
    let options = RecordOptions { bounce_domain: Some(BOUNCE_DOMAIN.to_owned()), ..RecordOptions::default() };
    let zone = zone_file::render(DOMAIN, &plan_of(&options, DOMAIN));
    assert!(zone.contains("; SPF: nothing to authorize, so no record is suggested."));
    assert!(!zone.contains("v=spf1"));
}

#[test]
fn the_bounce_mx_is_a_line_only_when_the_bounce_domain_is_inside_the_domain() {
    let zone_of = |bounce_domain: &str| {
        let options = RecordOptions { bounce_domain: Some(bounce_domain.to_owned()), ..options_of_server() };
        zone_file::render(DOMAIN, &plan_of(&options, DOMAIN))
    };
    let inside = zone_of("bounces.example.com");
    assert!(inside.contains("\nbounces.example.com. 3600 IN MX 10 mta.mail.test.\n"));
    assert!(!inside.contains("; MX bounces.example.com"));
    assert!(zone_of("notexample.com").contains("; MX notexample.com -> 10 mta.mail.test"));
}

#[test]
fn quotes_and_backslashes_are_escaped_in_zone_file_strings() {
    assert_eq!(zone_file::quoted_strings("a\"b\\c"), "\"a\\\"b\\\\c\"");
    assert_eq!(zone_file::quoted_strings(""), "\"\"");
}

#[test]
fn the_domain_settings_reach_the_record_options() {
    let settings = valid(&[
        ("Hostname", "MTA.Example.NET"),
        ("Delivery:BounceDomain", "Bounces.example.net"),
        ("Delivery:PublicSendingIp", "203.0.113.5"),
        ("Api:SpfInclude", "SPF.example.net."),
        ("Domains:DmarcPolicy", "quarantine"),
        ("Domains:DmarcReportAddress", "reports@example.net"),
        ("Domains:TlsReportAddress", "tls@example.net"),
        ("Domains:MtaStsMode", "enforce"),
        ("Domains:MtaStsMaxAge", "1.00:00:00"),
        ("Domains:MtaStsMx", "mx1.example.net mx2.example.net"),
    ]);
    let expected = RecordOptions {
        bounce_domain: Some("bounces.example.net".to_owned()),
        spf_include: Some("spf.example.net".to_owned()),
        server: Some("mta.example.net".to_owned()),
        sending_address: Some("203.0.113.5".parse().expect("an address")),
        dmarc_policy: DmarcPolicy::Quarantine,
        dmarc_report_address: Some("reports@example.net".to_owned()),
        tls_report_address: Some("tls@example.net".to_owned()),
        served_policy: Some(MtaStsPolicy {
            mode: PolicyMode::Enforce,
            mx_hosts: vec!["mx1.example.net".to_owned(), "mx2.example.net".to_owned()],
            max_age: Duration::from_secs(86_400),
        }),
        mail_servers: Some(MailServers {
            host: "mta.example.net".to_owned(),
            imap_port: Some(993),
            submission_port: 465,
        }),
        ..RecordOptions::default()
    };
    assert_eq!(RecordOptions::of_settings(&settings), expected);
}

#[test]
fn a_policy_without_listed_hosts_names_the_server() {
    let settings = valid(&[("Hostname", SERVER), ("Domains:MtaStsMode", "None")]);
    assert_eq!(RecordOptions::of_settings(&settings).served_policy, Some(policy(PolicyMode::None)));
}

#[test]
fn domain_settings_that_would_make_a_wrong_record_stop_the_start() {
    let refused = [
        ("Domains:Bootstrap", "ok.example.com, not_a_domain", "Domains:Bootstrap entry 'not_a_domain'"),
        ("Domains:DmarcPolicy", "maybe", "Domains:DmarcPolicy"),
        ("Domains:MtaStsMaxAge", "00:00:05", "Domains:MtaStsMaxAge"),
        ("Domains:MtaStsMx:0", "not a host", "Domains:MtaStsMx"),
        ("Domains:MtaStsMx:0", "mx.example.net.", "Domains:MtaStsMx"),
        ("Domains:MtaStsMx:0", "*.*.example.net", "Domains:MtaStsMx"),
        ("Domains:MtaStsMx:0", "mx", "Domains:MtaStsMx"),
        ("Domains:DmarcReportAddress", "a@b.test; ruf=mailto:x@y.test", "Domains:DmarcReportAddress"),
        ("Domains:DmarcReportAddress", "a@b.test c@d.test", "Domains:DmarcReportAddress"),
        ("Domains:DmarcReportAddress", "a@b.test,c@d.test", "Domains:DmarcReportAddress"),
        ("Domains:DmarcReportAddress", "no-at-sign", "Domains:DmarcReportAddress"),
        ("Domains:DmarcReportAddress", "https://reports.test/x", "Domains:DmarcReportAddress"),
        ("Domains:TlsReportAddress", "a@b.test\r\nv=STSv1", "Domains:TlsReportAddress"),
        ("Domains:TlsReportAddress", "a@b.test; x=y", "Domains:TlsReportAddress"),
        ("Domains:TlsReportAddress", "https://", "Domains:TlsReportAddress"),
    ];
    for (key, value, part) in refused {
        names_a_problem(&[(key, value)], part);
    }

    for mode in ["None", "Testing", "Enforce"] {
        let part = "Domains:MtaStsMode needs a fully qualified Hostname";
        names_a_problem(&[("Domains:MtaStsMode", mode), ("Hostname", "localhost")], part);
        let policy_hosts = ("Domains:MtaStsMx:0", "*.mx.example.net");
        let settings = [("Domains:MtaStsMode", mode), ("Hostname", "mta.example.net"), policy_hosts];
        assert!(problems(&settings).is_empty(), "{mode}");
    }
}

#[test]
fn report_addresses_in_the_documented_forms_are_accepted() {
    let accepted = [
        ("Domains:DmarcReportAddress", "dmarc-{domain}@ops.test"),
        ("Domains:DmarcReportAddress", "mailto:reports@ops.test"),
        ("Domains:TlsReportAddress", "tls@ops.test"),
        ("Domains:TlsReportAddress", "https://tls.ops.test/{domain}"),
    ];
    for setting in accepted {
        assert!(problems(&[setting]).is_empty(), "{setting:?}");
    }
}

#[test]
fn domains_to_register_come_as_separated_text_or_as_a_list() {
    let separated = valid(&[("Domains:Bootstrap", "a.example.com, b.example.org;c.example.net")]);
    assert_eq!(separated.domains.registered_at_start, ["a.example.com", "b.example.org", "c.example.net"]);
    let listed = valid(&[("Domains:Bootstrap:0", "a.example.com"), ("Domains:Bootstrap:1", "b.example.org")]);
    assert_eq!(listed.domains.registered_at_start, ["a.example.com", "b.example.org"]);
    assert!(valid(&[]).domains.registered_at_start.is_empty());
}
