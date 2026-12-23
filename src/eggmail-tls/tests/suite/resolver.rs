use std::sync::Arc;
use std::time::Duration;

use eggmail_tls::{DaneLookups, OutboundTlsPolicies, TlsDecision, TlsLevel, TlsPolicyKind, TlsPreferences};

use crate::mta_sts_policies::{Rig, body};

const DOMAIN: &str = "example.com";
const MX: &str = "mail.example.com";

struct Wiring {
    rig: Rig,
}

impl Wiring {
    fn new() -> Self {
        let rig = Rig::new();
        rig.publish("v1");
        rig.serve(body("enforce", "*.example.com", Duration::from_secs(3600)));
        Self { rig }
    }

    fn with_dane() -> Self {
        let wiring = Self::new();
        wiring.rig.dns.set_authenticated(true).tlsa(MX, 25, [3, 1, 1], &[0; 32]);
        wiring
    }

    async fn decide(self, preferences: TlsPreferences, is_mx_authenticated: bool) -> (TlsDecision, usize, usize) {
        let (dns, https) = (Arc::clone(&self.rig.dns), Arc::clone(&self.rig.https));
        let decided = decide_with(&self.into_policies(), DOMAIN, preferences, is_mx_authenticated).await;
        (decided, dns.query_count(), https.request_count())
    }

    fn into_policies(self) -> OutboundTlsPolicies {
        let dane = DaneLookups::new(self.rig.dns);
        OutboundTlsPolicies::new(Some(Arc::new(self.rig.policies)), Some(dane))
    }
}

async fn decide_with(
    policies: &OutboundTlsPolicies,
    domain: &str,
    preferences: TlsPreferences,
    is_mx_authenticated: bool,
) -> TlsDecision {
    let domain = policies.for_domain(domain, preferences).await;
    policies.for_host(&domain, MX, 25, is_mx_authenticated, None).await
}

#[tokio::test]
async fn one_policy_lookup_serves_every_host_of_the_domain() {
    let wiring = Wiring::new();
    let https = Arc::clone(&wiring.rig.https);
    let policies = wiring.into_policies();
    let domain = policies.for_domain("Example.com.", TlsPreferences::default()).await;

    for host in ["mx1.example.com", "mx2.example.com"] {
        let decided = policies.for_host(&domain, host, 25, false, None).await;

        assert_eq!((decided.kind, decided.blocked), (TlsPolicyKind::MtaStsEnforce, None));
    }

    assert!(policies.for_host(&domain, "mx.other.org", 25, false, None).await.blocked.is_some());
    assert_eq!(https.request_count(), 1);
}

#[tokio::test]
async fn dane_wins_only_when_the_mx_records_are_authenticated() {
    let (authenticated, ..) = Wiring::with_dane().decide(TlsPreferences::default(), true).await;
    let (not_authenticated, ..) = Wiring::with_dane().decide(TlsPreferences::default(), false).await;

    assert_eq!(authenticated.kind, TlsPolicyKind::Dane);
    assert_eq!(not_authenticated.kind, TlsPolicyKind::MtaStsEnforce);
}

#[tokio::test]
async fn what_is_switched_off_is_never_looked_up() {
    let without_policies = TlsPreferences { uses_mta_sts: false, uses_dane: false, ..TlsPreferences::default() };
    let without_tls = TlsPreferences { level: TlsLevel::None, ..TlsPreferences::default() };
    for (preferences, kind) in
        [(without_policies, TlsPolicyKind::Opportunistic), (without_tls, TlsPolicyKind::Disabled)]
    {
        let (decided, queries, requests) = Wiring::with_dane().decide(preferences, true).await;

        assert_eq!((decided.kind, queries, requests), (kind, 0, 0));
    }
}

#[tokio::test]
async fn without_sources_or_a_valid_domain_the_level_decides() {
    let policies = OutboundTlsPolicies::default();
    let verify = TlsPreferences { level: TlsLevel::Verify, ..TlsPreferences::default() };

    assert_eq!(decide_with(&policies, DOMAIN, verify, true).await.kind, TlsPolicyKind::Verify);
    let invalid = decide_with(&policies, "Not A Domain.", TlsPreferences::default(), false).await;
    assert_eq!((invalid.kind, invalid.recipient_domain.as_str()), (TlsPolicyKind::Opportunistic, "not a domain"));
}
