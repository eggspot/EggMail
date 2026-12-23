use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_core::BoxFuture;
use eggmail_core::clock::SystemClock;
use eggmail_dkim::dns_record;
use eggmail_dns::{DnsError, DnsResolver, DnsResponse, RecordType};
use eggmail_policy::RecordsCheck;
use eggmail_server::domains::checker::{DomainCheck, DomainChecker, Finding, MAX_PARALLEL_RECORDS, RecordStatus};
use eggmail_server::domains::records::{ExpectedRecord, RecordOptions, RecordPurpose, RecordValue};
use eggmail_testkit::StaticDns;

use crate::domain_records::{
    BOUNCE_DOMAIN, DOMAIN, SENDING_ADDRESS, SERVER, full_options, full_plan, inbound_mx, new_public_key,
    options_of_server, plan_for_mail_apps, plan_of, record_of,
};

const SHORT: Duration = Duration::from_millis(200);

type Texts<'a> = &'a [(&'a str, &'a str)];
type Exchangers<'a> = &'a [(u16, &'a str)];
type Services<'a> = &'a [(u16, u16, &'a str)];

async fn check(dns: impl DnsResolver + 'static, expected: &[ExpectedRecord]) -> DomainCheck {
    checker(dns).check(expected).await
}

fn checker(dns: impl DnsResolver + 'static) -> DomainChecker {
    DomainChecker::new(Arc::new(dns), Arc::new(SystemClock))
}

fn zone(publish: impl FnOnce(&StaticDns) -> &StaticDns) -> StaticDns {
    let dns = StaticDns::default();
    publish(&dns);
    dns
}

async fn finding(dns: StaticDns, record: &ExpectedRecord) -> Finding {
    let mut result = check(dns, std::slice::from_ref(record)).await;
    assert_eq!(result.records.len(), 1);
    result.records.remove(0).finding
}

async fn finds(dns: StaticDns, record: &ExpectedRecord, status: RecordStatus, found: Option<&str>) {
    let finding = finding(dns, record).await;
    assert_eq!((finding.status, finding.found.as_deref()), (status, found), "{:?}", record.purpose);
}

fn publish<'d>(dns: &'d StaticDns, record: &ExpectedRecord) -> &'d StaticDns {
    match &record.value {
        RecordValue::Txt(text) => dns.txt(&record.host, text),
        RecordValue::Cname(target) => dns.cname(&record.host, target),
        RecordValue::Mx { preference, host } => dns.mx(&record.host, *preference, host),
        RecordValue::Srv { port, host } => dns.srv(&record.host, 0, *port, host),
        RecordValue::Ptr(name) => dns.address(SERVER, SENDING_ADDRESS).ptr(SENDING_ADDRESS, name),
    }
}

fn status_of(result: &DomainCheck, purpose: RecordPurpose) -> RecordStatus {
    let record = result.records.iter().find(|record| record.expected.purpose == purpose);
    record.unwrap_or_else(|| panic!("{purpose:?} is checked")).finding.status
}

#[tokio::test]
async fn a_dkim_record_is_compared_by_its_key() {
    let plan = full_plan();
    let record = record_of(&plan, RecordPurpose::Dkim);
    let (host, value) = (&record.host, record.value.to_string());
    let another = dns_record::value(&new_public_key());
    assert!(value.len() > 255);

    finds(zone(|dns| publish(dns, record)), record, RecordStatus::Correct, Some(&value)).await;
    finds(StaticDns::default(), record, RecordStatus::Missing, None).await;
    finds(zone(|dns| dns.txt(host, &another)), record, RecordStatus::Mismatch, Some(&another)).await;
    let text = "this is not a key";
    finds(zone(|dns| dns.txt(host, text)), record, RecordStatus::Invalid, Some(text)).await;
    let both = zone(|dns| dns.txt(host, &another).txt(host, &value));
    finds(both, record, RecordStatus::Correct, Some(&value)).await;
}

#[tokio::test]
async fn the_return_path_has_to_lead_to_the_bounce_domain() {
    let plan = full_plan();
    let record = record_of(&plan, RecordPurpose::ReturnPath);
    let host = &record.host;
    let hop = "hop.dns-provider.test";
    let cases = [
        (zone(|dns| dns.cname(host, "Bounces.Mail.Test.")), RecordStatus::Correct, Some(BOUNCE_DOMAIN)),
        (zone(|dns| dns.txt(host, "unrelated")), RecordStatus::Missing, None),
        (zone(|dns| dns.cname(host, "other.test")), RecordStatus::Mismatch, Some("other.test")),
        (
            zone(|dns| dns.cname(host, hop).cname(hop, BOUNCE_DOMAIN)),
            RecordStatus::Correct,
            Some("hop.dns-provider.test -> bounces.mail.test"),
        ),
        (
            zone(|dns| dns.cname(host, hop).cname(hop, "elsewhere.test")),
            RecordStatus::Mismatch,
            Some("hop.dns-provider.test -> elsewhere.test"),
        ),
    ];
    for (dns, status, found) in cases {
        finds(dns, record, status, found).await;
    }
}

#[tokio::test]
async fn a_loop_of_aliases_ends_the_check() {
    let plan = full_plan();
    let record = record_of(&plan, RecordPurpose::ReturnPath);
    let looped = zone(|dns| dns.cname(&record.host, "a.test").cname("a.test", "b.test").cname("b.test", "a.test"));
    assert_eq!(finding(looped, record).await.status, RecordStatus::Mismatch);
}

#[tokio::test]
async fn spf_is_judged_by_what_the_record_authorizes() {
    let plan = full_plan();
    let record = record_of(&plan, RecordPurpose::Spf);
    let cases: [(Texts<'_>, RecordStatus, Option<&str>); 11] = [
        (&[(DOMAIN, "v=spf1 ip4:192.0.2.10 ~all")], RecordStatus::Correct, Some("v=spf1 ip4:192.0.2.10 ~all")),
        (
            &[(DOMAIN, "v=spf1 IP4:192.0.2.10 include:x.test -all"), (DOMAIN, "google-site-verification=abc")],
            RecordStatus::Correct,
            Some("v=spf1 IP4:192.0.2.10 include:x.test -all"),
        ),
        (&[(DOMAIN, "v=spf1 ip4:192.0.2.0/24 -all")], RecordStatus::Correct, Some("v=spf1 ip4:192.0.2.0/24 -all")),
        (
            &[(DOMAIN, "v=spf1 include:_spf.ops.test -all"), ("_spf.ops.test", "v=spf1 ip4:192.0.2.10 -all")],
            RecordStatus::Correct,
            Some("v=spf1 include:_spf.ops.test -all"),
        ),
        (&[(DOMAIN, "v=spf1 a:mta.mail.test -all")], RecordStatus::Correct, Some("v=spf1 a:mta.mail.test -all")),
        (
            &[(DOMAIN, "v=spf1 ip4:198.51.100.0/24 -all")],
            RecordStatus::Mismatch,
            Some("v=spf1 ip4:198.51.100.0/24 -all"),
        ),
        (&[(DOMAIN, "v=spf1 -all")], RecordStatus::Mismatch, Some("v=spf1 -all")),
        (
            &[(DOMAIN, "v=spf1 include:_spf.other.test ~all"), ("_spf.other.test", "v=spf1 ip4:198.51.100.1 -all")],
            RecordStatus::Mismatch,
            Some("v=spf1 include:_spf.other.test ~all"),
        ),
        (&[(DOMAIN, "google-site-verification=abc")], RecordStatus::Missing, None),
        (&[(DOMAIN, "v=spf10 ip4:192.0.2.10")], RecordStatus::Missing, None),
        (
            &[(DOMAIN, "v=spf1 ip4:192.0.2.10 ~all"), (DOMAIN, "v=spf1 include:x.test ~all")],
            RecordStatus::Invalid,
            Some("v=spf1 ip4:192.0.2.10 ~all | v=spf1 include:x.test ~all"),
        ),
    ];
    for (texts, status, found) in cases {
        let dns = zone(|dns| {
            texts.iter().fold(dns.address(SERVER, SENDING_ADDRESS), |dns, (name, text)| dns.txt(name, text))
        });
        finds(dns, record, status, found).await;
    }
}

#[tokio::test]
async fn an_spf_include_without_an_address_is_looked_for_in_the_record() {
    let options = RecordOptions { spf_include: Some("spf.egg.test".to_owned()), ..RecordOptions::default() };
    let plan = plan_of(&options, DOMAIN);
    let record = record_of(&plan, RecordPurpose::Spf);
    let cases = [
        ("v=spf1 include:spf.egg.test include:other.test ~all", RecordStatus::Correct),
        ("v=spf1 include:other.test ~all", RecordStatus::Mismatch),
    ];
    for (text, status) in cases {
        finds(zone(|dns| dns.txt(DOMAIN, text)), record, status, Some(text)).await;
    }
}

#[tokio::test]
async fn any_valid_dmarc_policy_is_correct() {
    let plan = full_plan();
    let record = record_of(&plan, RecordPurpose::Dmarc);
    let cases = [
        ("v=DMARC1; p=none; rua=mailto:dmarc@example.com", RecordStatus::Correct),
        ("v=DMARC1;p=REJECT", RecordStatus::Correct),
        ("v=DMARC1; rua=mailto:x@example.com", RecordStatus::Invalid),
    ];
    for (text, status) in cases {
        finds(zone(|dns| dns.txt(&record.host, text)), record, status, Some(text)).await;
    }

    finds(StaticDns::default(), record, RecordStatus::Missing, None).await;
    let two = zone(|dns| dns.txt(&record.host, "v=DMARC1; p=none").txt(&record.host, "v=DMARC1; p=reject"));
    finds(two, record, RecordStatus::Invalid, Some("v=DMARC1; p=none | v=DMARC1; p=reject")).await;
}

#[tokio::test]
async fn a_subdomain_inherits_the_dmarc_record_of_its_organizational_domain() {
    let reject = "v=DMARC1; p=reject";
    let cases: [(&str, Texts<'_>, RecordStatus, Option<&str>); 5] = [
        (
            "mail.example.com",
            &[("_dmarc.example.com", reject)],
            RecordStatus::Correct,
            Some("inherited from _dmarc.example.com: v=DMARC1; p=reject"),
        ),
        ("mail.example.com", &[], RecordStatus::Missing, None),
        (
            "mail.example.com",
            &[("_dmarc.mail.example.com", "v=DMARC1"), ("_dmarc.example.com", reject)],
            RecordStatus::Invalid,
            Some("v=DMARC1"),
        ),
        (
            "a.b.example.co.uk",
            &[("_dmarc.example.co.uk", "v=DMARC1; p=none"), ("_dmarc.co.uk", reject)],
            RecordStatus::Correct,
            Some("inherited from _dmarc.example.co.uk: v=DMARC1; p=none"),
        ),
        ("example.co.uk", &[("_dmarc.co.uk", reject)], RecordStatus::Missing, None),
    ];
    for (domain, texts, status, found) in cases {
        let plan = plan_of(&full_options(), domain);
        let dns = zone(|dns| texts.iter().fold(dns, |dns, (name, text)| dns.txt(name, text)));
        finds(dns, record_of(&plan, RecordPurpose::Dmarc), status, found).await;
    }
}

#[tokio::test]
async fn text_records_of_tls_reports_and_policies_are_checked_by_their_tags() {
    let plan = full_plan();
    let (reports, policy) = (record_of(&plan, RecordPurpose::TlsRpt), record_of(&plan, RecordPurpose::MtaSts));
    let cases = [
        (reports, reports.value.to_string(), RecordStatus::Correct),
        (reports, "v=TLSRPTv1; rua=https://reports.test/x,mailto:a@b.test".to_owned(), RecordStatus::Correct),
        (reports, "v=TLSRPTv1; rua=ftp://x.test".to_owned(), RecordStatus::Invalid),
        (reports, "v=TLSRPTv1".to_owned(), RecordStatus::Invalid),
        (policy, policy.value.to_string(), RecordStatus::Correct),
        (policy, "v=STSv1; id=20200101T000000".to_owned(), RecordStatus::Mismatch),
        (policy, "v=STSv1".to_owned(), RecordStatus::Invalid),
        (policy, "v=STSv1; id=bad id!".to_owned(), RecordStatus::Invalid),
    ];
    for (record, text, status) in cases {
        finds(zone(|dns| dns.txt(&record.host, &text)), record, status, Some(&text)).await;
    }

    finds(StaticDns::default(), reports, RecordStatus::Missing, None).await;
    finds(StaticDns::default(), policy, RecordStatus::Missing, None).await;
}

#[tokio::test]
async fn the_policy_host_has_to_reach_the_server_by_name_or_address() {
    let plan = full_plan();
    let record = record_of(&plan, RecordPurpose::MtaStsHost);
    let host = &record.host;
    let elsewhere = "198.51.100.7";
    let with_server =
        |publish: &dyn Fn(&StaticDns) -> &StaticDns| zone(|dns| publish(dns.address(SERVER, SENDING_ADDRESS)));
    let cases = [
        (zone(|dns| dns.cname(host, SERVER)), RecordStatus::Correct, Some(SERVER)),
        (
            zone(|dns| dns.cname(host, "hop.test").cname("hop.test", SERVER)),
            RecordStatus::Correct,
            Some("hop.test -> mta.mail.test"),
        ),
        (
            with_server(&|dns| dns.cname(host, "alias.mail.test").address("alias.mail.test", SENDING_ADDRESS)),
            RecordStatus::Correct,
            Some("alias.mail.test"),
        ),
        (with_server(&|dns| dns.address(host, SENDING_ADDRESS)), RecordStatus::Correct, Some(SENDING_ADDRESS)),
        (StaticDns::default(), RecordStatus::Missing, None),
        (
            with_server(&|dns| dns.cname(host, "elsewhere.test").address("elsewhere.test", elsewhere)),
            RecordStatus::Mismatch,
            Some("elsewhere.test"),
        ),
        (with_server(&|dns| dns.address(host, elsewhere)), RecordStatus::Mismatch, Some(elsewhere)),
    ];
    for (dns, status, found) in cases {
        finds(dns, record, status, found).await;
    }
}

#[tokio::test]
async fn bounces_may_have_a_backup_but_inbound_mail_must_reach_this_server_first() {
    let plan = full_plan();
    let (bounces, inbound) = (record_of(&plan, RecordPurpose::BounceMx), &inbound_mx());
    let behind_a_backup = Some("5 backup.mail.test, 20 mta.mail.test");
    let cases: [(&ExpectedRecord, Exchangers<'_>, RecordStatus, Option<&str>); 8] = [
        (bounces, &[(10, SERVER)], RecordStatus::Correct, Some("10 mta.mail.test")),
        (bounces, &[(20, SERVER), (5, "backup.mail.test")], RecordStatus::Correct, behind_a_backup),
        (bounces, &[], RecordStatus::Missing, None),
        (bounces, &[(10, "mx.elsewhere.test")], RecordStatus::Mismatch, Some("10 mx.elsewhere.test")),
        (inbound, &[(10, SERVER)], RecordStatus::Correct, Some("10 mta.mail.test")),
        (
            inbound,
            &[(10, "other.mail.test"), (10, SERVER)],
            RecordStatus::Correct,
            Some("10 other.mail.test, 10 mta.mail.test"),
        ),
        (inbound, &[(5, "backup.mail.test"), (20, SERVER)], RecordStatus::Mismatch, behind_a_backup),
        (inbound, &[(10, "mx.elsewhere.test")], RecordStatus::Mismatch, Some("10 mx.elsewhere.test")),
    ];
    for (record, exchangers, status, found) in cases {
        let dns = zone(|dns| {
            let unrelated = dns.txt(&record.host, "unrelated");
            exchangers.iter().fold(unrelated, |dns, (preference, host)| dns.mx(&record.host, *preference, host))
        });
        finds(dns, record, status, found).await;
    }
}

#[tokio::test]
async fn mail_apps_have_to_be_led_to_this_server_first() {
    let plan = plan_for_mail_apps();
    let record = record_of(&plan, RecordPurpose::ImapService);
    let cases: [(Services<'_>, RecordStatus, Option<&str>); 6] = [
        (&[(0, 993, SERVER)], RecordStatus::Correct, Some("0 1 993 mta.mail.test")),
        (&[], RecordStatus::Missing, None),
        (&[(0, 4993, SERVER)], RecordStatus::Mismatch, Some("0 1 4993 mta.mail.test")),
        (&[(0, 993, "imap.elsewhere.test")], RecordStatus::Mismatch, Some("0 1 993 imap.elsewhere.test")),
        (
            &[(20, 993, "imap.elsewhere.test"), (10, 993, SERVER)],
            RecordStatus::Correct,
            Some("10 1 993 mta.mail.test, 20 1 993 imap.elsewhere.test"),
        ),
        (
            &[(20, 993, SERVER), (10, 993, "imap.elsewhere.test")],
            RecordStatus::Mismatch,
            Some("10 1 993 imap.elsewhere.test, 20 1 993 mta.mail.test"),
        ),
    ];
    for (services, status, found) in cases {
        let dns = zone(|dns| {
            let unrelated = dns.txt(&record.host, "unrelated");
            services.iter().fold(unrelated, |dns, (priority, port, host)| dns.srv(&record.host, *priority, *port, host))
        });
        finds(dns, record, status, found).await;
    }
}

#[tokio::test]
async fn reverse_dns_of_the_sending_address_has_to_be_the_server() {
    let plan = full_plan();
    let record = record_of(&plan, RecordPurpose::ReverseDns);
    let provider = "static-192-0-2-10.isp.test";
    finds(zone(|dns| dns.ptr(SENDING_ADDRESS, SERVER)), record, RecordStatus::Correct, Some(SERVER)).await;
    finds(StaticDns::default(), record, RecordStatus::Missing, None).await;
    finds(zone(|dns| dns.ptr(SENDING_ADDRESS, provider)), record, RecordStatus::Mismatch, Some(provider)).await;
}

#[tokio::test]
async fn without_a_configured_address_the_addresses_of_the_server_are_reversed() {
    let plan = plan_of(&options_of_server(), DOMAIN);
    let record = record_of(&plan, RecordPurpose::ReverseDns);
    assert_eq!(record.host, SERVER);
    let named = |name: &str| zone(|dns| dns.address(SERVER, SENDING_ADDRESS).ptr(SENDING_ADDRESS, name));
    finds(named(SERVER), record, RecordStatus::Correct, Some("192.0.2.10 -> mta.mail.test")).await;
    finds(named("other.test"), record, RecordStatus::Mismatch, Some("192.0.2.10 -> other.test")).await;
    finds(StaticDns::default(), record, RecordStatus::Missing, None).await;
}

#[tokio::test]
async fn only_the_required_records_decide_whether_the_domain_is_correct() {
    let plan = full_plan();
    let everything = zone(|dns| plan.iter().fold(dns, publish));
    let result = check(everything, &plan).await;
    assert_eq!((result.outcome, &result.problem), (RecordsCheck::AllCorrect, &None));
    for record in &result.records {
        assert_eq!(record.finding.status, RecordStatus::Correct, "{:?}", record.expected.purpose);
    }

    let result = check(zone(|dns| publish_required(dns, &plan)), &plan).await;
    assert_eq!(result.outcome, RecordsCheck::AllCorrect);
    let missing = result.records.iter().filter(|record| record.finding.status == RecordStatus::Missing);
    assert_eq!(missing.count(), 7);
}

fn publish_required<'d>(dns: &'d StaticDns, plan: &[ExpectedRecord]) -> &'d StaticDns {
    plan.iter().filter(|record| record.is_required).fold(dns, publish)
}

#[tokio::test]
async fn a_dns_failure_on_a_recommended_record_never_fails_the_domain() {
    let plan = full_plan();
    let dns = zone(|dns| {
        publish_required(dns, &plan)
            .fail("_smtp._tls.example.com", RecordType::TXT)
            .fail(BOUNCE_DOMAIN, RecordType::MX)
            .fail("10.2.0.192.in-addr.arpa", RecordType::PTR)
    });
    let result = check(dns, &plan).await;
    assert_eq!(result.outcome, RecordsCheck::AllCorrect);
    for purpose in [RecordPurpose::TlsRpt, RecordPurpose::BounceMx, RecordPurpose::ReverseDns] {
        assert_eq!(status_of(&result, purpose), RecordStatus::Pending, "{purpose:?}");
    }
}

#[tokio::test]
async fn a_problem_names_the_record_and_outranks_a_dns_failure() {
    let plan = full_plan();
    let (dkim, return_path) = (&plan[0], &plan[1]);
    let missing = check(zone(|dns| publish(dns, return_path)), &plan).await;
    assert_eq!(missing.outcome, RecordsCheck::NotCorrect);
    let problem = "DKIM record egg202610._domainkey.example.com is missing";
    assert_eq!(missing.problem.as_deref(), Some(problem));

    let failing = zone(|dns| publish(dns, return_path).fail(&dkim.host, RecordType::TXT));
    let unknown = check(failing, &plan).await;
    assert_eq!(unknown.outcome, RecordsCheck::DnsTemporaryFailure);
    assert_eq!(unknown.problem.as_deref(), Some("DNS lookup failed"));
    assert_eq!(status_of(&unknown, RecordPurpose::Dkim), RecordStatus::Pending);

    let both = check(zone(|dns| dns.fail(&dkim.host, RecordType::TXT)), &plan).await;
    assert_eq!(both.outcome, RecordsCheck::NotCorrect);
    assert_eq!(both.problem.as_deref(), Some("Return-path record bounce.example.com is missing"));
}

struct SlowDns {
    zone: StaticDns,
    stalled: String,
    running: Arc<Running>,
}

#[derive(Default)]
struct Running {
    now: AtomicUsize,
    most: AtomicUsize,
}

struct Lookup<'r>(&'r Running);

impl<'r> Lookup<'r> {
    fn start(running: &'r Running) -> Self {
        let now = running.now.fetch_add(1, Ordering::Relaxed) + 1;
        running.most.fetch_max(now, Ordering::Relaxed);
        Self(running)
    }
}

impl Drop for Lookup<'_> {
    fn drop(&mut self) {
        self.0.now.fetch_sub(1, Ordering::Relaxed);
    }
}

impl DnsResolver for SlowDns {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        Box::pin(async move {
            let _lookup = Lookup::start(&self.running);
            if name == self.stalled {
                std::future::pending::<()>().await;
            }

            tokio::task::yield_now().await;
            self.zone.query(name, record_type).await
        })
    }
}

#[tokio::test]
async fn a_lookup_that_never_answers_is_pending_and_the_others_are_still_checked() {
    let plan = full_plan();
    let stalled = record_of(&plan, RecordPurpose::Dmarc).host.clone();
    let dns = SlowDns { zone: zone(|dns| publish_required(dns, &plan)), stalled, running: Arc::default() };
    let result = checker(dns).with_record_timeout(SHORT).check(&plan).await;
    assert_eq!(status_of(&result, RecordPurpose::Dmarc), RecordStatus::Pending);
    assert_eq!(result.outcome, RecordsCheck::AllCorrect);
    assert!(result.records.iter().map(|record| &record.expected).eq(&plan));
}

#[tokio::test]
async fn a_required_record_that_never_answers_is_a_temporary_failure() {
    let plan = &full_plan()[..1];
    let dns = SlowDns { zone: StaticDns::default(), stalled: plan[0].host.clone(), running: Arc::default() };
    let result = checker(dns).with_record_timeout(SHORT).check(plan).await;
    assert_eq!(result.outcome, RecordsCheck::DnsTemporaryFailure);
    assert_eq!(status_of(&result, RecordPurpose::Dkim), RecordStatus::Pending);
}

#[tokio::test]
async fn lookups_run_together_but_never_more_than_the_limit() {
    let running = Arc::<Running>::default();
    let dns = SlowDns { zone: StaticDns::default(), stalled: String::new(), running: Arc::clone(&running) };
    check(dns, &full_plan()).await;
    let most = running.most.load(Ordering::Relaxed);
    let lookups_per_record = 2;
    assert!((2..=MAX_PARALLEL_RECORDS * lookups_per_record).contains(&most), "{most}");
}

#[test]
fn stored_statuses_are_read_back() {
    for status in RecordStatus::ALL {
        assert_eq!(RecordStatus::named(status.name()), status);
    }

    assert_eq!(RecordStatus::named("from a later version"), RecordStatus::Pending);
}
