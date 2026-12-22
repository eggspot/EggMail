use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use eggmail_core::SystemClock;
use eggmail_testkit::{ScriptedHttps, StaticDns, https_response};
use eggmail_tls::mta_sts::MtaStsOptions;
use eggmail_tls::reporting::{FailedSession, ReportLimits, TlsReportCollector};
use eggmail_tls::{MtaStsFetcher, MtaStsPolicies, OutboundTlsPolicies};

use crate::rig::{MX_HOST, RECIPIENT, RemoteOptions, Rig, RigOptions, eventually};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const PUBLIC_ADDRESS: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 7));

fn failed_sessions(collector: &TlsReportCollector) -> Vec<FailedSession> {
    let policies = collector.snapshot().into_iter().flat_map(|totals| totals.policies);
    policies.flat_map(|policy| policy.failure_details).map(|detail| detail.session).collect()
}

async fn reported_failure(policy_host: &str, public: Option<IpAddr>, reports_non_public: bool) -> FailedSession {
    let clock = Arc::new(SystemClock);
    let dns = Arc::new(StaticDns::default());
    dns.txt("_mta-sts.dest.example", "v=STSv1; id=1");
    let policy = format!("version: STSv1\nmode: enforce\nmx: {policy_host}\nmax_age: 86400\n");
    let https = ScriptedHttps::answering(move |_| Ok(https_response(200, "text/plain", policy.as_str())));
    let policies =
        MtaStsPolicies::new(dns.clone(), MtaStsFetcher::new(https), clock.clone(), MtaStsOptions::default());
    let collector = Arc::new(TlsReportCollector::new(clock, ReportLimits::default()));
    let mut options = RigOptions {
        dns,
        remote: RemoteOptions { offers_start_tls: true, ..RemoteOptions::default() },
        tls: OutboundTlsPolicies::new(Some(Arc::new(policies)), None),
        tls_reports: Some(Arc::clone(&collector)),
        ..RigOptions::default()
    };
    options.delivery.public_sending_address = public;
    options.delivery.reports_non_public_sending_address = reports_non_public;
    let rig = Rig::start(options).await;
    rig.send_to(&[RECIPIENT]).await;
    eventually("a failure is reported", async || !failed_sessions(&collector).is_empty()).await;
    assert!(rig.remote.messages().is_empty());
    failed_sessions(&collector).remove(0)
}

#[tokio::test]
async fn a_failure_names_the_sending_address_only_when_it_is_public_or_asked_for() {
    let cases = [
        (None, false, None),
        (None, true, Some(LOOPBACK)),
        (Some(PUBLIC_ADDRESS), false, Some(PUBLIC_ADDRESS)),
    ];
    for (public, reports_non_public, expected) in cases {
        for policy_host in [MX_HOST, "other.example"] {
            let session = reported_failure(policy_host, public, reports_non_public).await;
            assert_eq!(session.sending_address, expected, "{policy_host}");
            assert_eq!(session.mx_host, MX_HOST);
        }
    }
}
