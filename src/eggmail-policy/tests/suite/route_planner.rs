use std::sync::Arc;

use eggmail_core::Clock as _;
use eggmail_policy::route_health::CircuitState;
use eggmail_policy::{HealthKey, RouteHealth, RouteHealthOptions, RoutePlan, RoutePlanner, RouteResult, RouteStep};
use eggmail_storage::records::RelayRoute;
use eggmail_testkit::ManualClock;
use uuid::Uuid;

use crate::support::{MINUTE, clock};

struct Setup {
    planner: RoutePlanner,
    health: Arc<RouteHealth>,
    clock: Arc<ManualClock>,
}

impl Setup {
    fn with(relays: Vec<RelayRoute>) -> Self {
        let clock = clock();
        let options =
            RouteHealthOptions { failures_until_open: 2, probe_timeout: MINUTE, ..RouteHealthOptions::default() };
        let health = RouteHealth::new(clock.clone(), options).expect("valid options");
        let planner = RoutePlanner::new(Arc::clone(&health));
        planner.update_relays(relays);
        Self { planner, health, clock }
    }

    fn names(&self, domain: &str) -> Vec<String> {
        names(&self.planner.plan(None, domain))
    }

    fn open(&self, route: &str) {
        for _ in 0..2 {
            self.health.report_failure(&HealthKey::route(route));
        }
    }
}

fn names(plan: &RoutePlan) -> Vec<String> {
    plan.steps.iter().map(|step| step.name().to_owned()).collect()
}

fn relay(name: &str, priority: i64, domains: &[&str]) -> RelayRoute {
    RelayRoute {
        id: Uuid::new_v4(),
        name: name.to_owned(),
        host: format!("{name}.relay.example"),
        port: 587,
        tls_mode: "opportunistic".to_owned(),
        user_name: None,
        password_protected: None,
        priority,
        enabled: true,
        domains: domains.iter().map(|domain| (*domain).to_owned()).collect(),
        sending_domains: Vec::new(),
    }
}

fn relay_for_senders(name: &str, priority: i64, sending_domains: &[&str]) -> RelayRoute {
    let sending_domains = sending_domains.iter().map(|domain| (*domain).to_owned()).collect();
    RelayRoute { sending_domains, ..relay(name, priority, &["*"]) }
}

#[test]
fn mail_goes_directly_unless_a_relay_takes_the_domain() {
    let setup = Setup::with(vec![relay("smart-host", 1, &["customer.com"])]);
    assert_eq!(setup.names("other.com"), ["direct"]);
    assert_eq!(setup.names("sub.customer.com"), ["direct"]);
    assert_eq!(setup.names("customer.com"), ["direct", "smart-host"]);
    assert_eq!(setup.names("CUSTOMER.com."), ["direct", "smart-host"]);
    let plan = setup.planner.plan(None, "customer.com");
    assert!(matches!(&plan.steps[0], RouteStep::Direct));
    assert!(matches!(&plan.steps[1], RouteStep::Relay(relay) if relay.port == 587));
}

#[test]
fn relays_follow_direct_delivery_by_priority_and_then_name() {
    let domains = ["example.com"];
    let setup = Setup::with(vec![
        relay("slow", 20, &domains),
        relay("backup-b", 10, &domains),
        relay("backup-a", 10, &domains),
        relay("first", 1, &domains),
    ]);
    assert_eq!(setup.names("example.com"), ["direct", "first", "backup-a", "backup-b", "slow"]);
}

#[test]
fn a_relay_can_take_subdomains_or_every_domain() {
    let setup = Setup::with(vec![relay("subdomains", 1, &["*.customer.com"]), relay("all", 2, &["*"])]);
    assert_eq!(setup.names("customer.com"), ["direct", "all"]);
    assert_eq!(setup.names("mail.customer.com"), ["direct", "subdomains", "all"]);
    assert_eq!(setup.names("a.b.customer.com"), ["direct", "subdomains", "all"]);
    assert_eq!(setup.names("notcustomer.com"), ["direct", "all"]);
}

#[test]
fn relays_that_are_off_or_take_no_domain_are_never_planned() {
    let off = RelayRoute { enabled: false, ..relay("off", 1, &["example.com"]) };
    let setup = Setup::with(vec![off, relay("empty", 2, &[]), relay("blank", 3, &[" ", ""])]);
    assert_eq!(setup.names("example.com"), ["direct"]);
}

#[test]
fn mail_of_a_sending_domain_with_its_own_relays_leaves_only_through_them() {
    let partner_only = RelayRoute { domains: vec!["partner.com".to_owned()], ..relay_for_senders("p", 3, &["b.org"]) };
    let setup = Setup::with(vec![
        relay("smart-host", 1, &["*"]),
        relay_for_senders("second", 9, &["home.org"]),
        relay_for_senders("first", 2, &["Home.org.", "a.org"]),
        partner_only,
    ]);
    for (sending_domain, recipient_domain, expected) in [
        (Some("home.org"), "customer.com", vec!["first", "second"]),
        (Some("HOME.ORG"), "customer.com", vec!["first", "second"]),
        (Some("a.org"), "customer.com", vec!["first"]),
        (Some("mail.home.org"), "customer.com", vec!["direct", "smart-host"]),
        (Some("b.org"), "partner.com", vec!["p"]),
        (Some("b.org"), "customer.com", vec!["direct", "smart-host"]),
        (Some("other.org"), "customer.com", vec!["direct", "smart-host"]),
        (None, "customer.com", vec!["direct", "smart-host"]),
    ] {
        let plan = setup.planner.plan(sending_domain, recipient_domain);
        assert_eq!(names(&plan), expected, "{sending_domain:?} to {recipient_domain}");
    }
}

#[test]
fn mail_waits_for_its_only_way_out_instead_of_going_directly() {
    let relays = ["gateway", "second-gateway"].map(|name| relay_for_senders(name, 1, &["home.org"]));
    let setup = Setup::with(relays.to_vec());
    setup.open("gateway");
    setup.clock.advance(2 * MINUTE);
    setup.open("second-gateway");
    let plan = setup.planner.plan(Some("home.org"), "customer.com");
    assert!(plan.steps.is_empty());
    assert_eq!(plan.retry_not_before, Some(setup.clock.now() + 3 * MINUTE));
}

#[test]
fn a_route_with_an_open_circuit_is_left_out() {
    let setup = Setup::with(vec![relay("relay", 1, &["example.com"])]);
    setup.open("direct");
    let plan = setup.planner.plan(None, "example.com");
    assert_eq!(names(&plan), ["relay"]);
    assert_eq!(plan.retry_not_before, None);
}

#[test]
fn a_few_unreachable_domains_never_hold_the_mail_of_all_others() {
    let setup = Setup::with(vec![relay("relay", 1, &["example.com"])]);
    setup.open("direct");
    setup.open("relay");
    for domain in ["other.com", "example.com"] {
        let plan = setup.planner.plan(None, domain);
        assert_eq!((names(&plan), plan.retry_not_before), (vec!["direct".to_owned()], None), "{domain}");
        assert!(setup.planner.may_begin(&plan.steps[0]), "{domain}");
    }
}

#[test]
fn only_a_failed_connection_leads_to_the_next_route() {
    let cases = [
        (RouteResult::ConnectTimeout, true),
        (RouteResult::ConnectRefused, true),
        (RouteResult::Delivered, false),
        (RouteResult::TemporaryReply, false),
        (RouteResult::PermanentReply, false),
        (RouteResult::TlsPolicyFailure, false),
        (RouteResult::ConnectionDropped, false),
    ];
    for (result, expected) in cases {
        assert_eq!(result.is_connect_failure(), expected, "{result:?}");
    }
}

#[test]
fn failed_connections_open_the_circuit_and_any_reply_closes_it() {
    let setup = Setup::with(vec![relay("relay", 1, &["example.com"])]);
    let direct = RouteStep::Direct;
    setup.planner.report(&direct, RouteResult::ConnectTimeout);
    assert_eq!(setup.names("example.com"), ["direct", "relay"]);
    setup.planner.report(&direct, RouteResult::ConnectRefused);
    assert_eq!(setup.names("example.com"), ["relay"]);

    setup.clock.advance(5 * MINUTE);
    let plan = setup.planner.plan(None, "example.com");
    assert_eq!(names(&plan), ["direct", "relay"]);
    assert!(setup.planner.may_begin(&plan.steps[0]));
    assert_eq!(setup.names("example.com"), ["relay"]);
    assert!(setup.planner.may_begin(&plan.steps[1]));
    setup.planner.report(&direct, RouteResult::PermanentReply);
    assert_eq!(setup.health.state(&direct.health_key()), CircuitState::Closed);
}

#[test]
fn a_dropped_connection_says_nothing_about_the_route() {
    let setup = Setup::with(Vec::new());
    for _ in 0..3 {
        setup.planner.report(&RouteStep::Direct, RouteResult::ConnectionDropped);
    }
    assert_eq!(setup.names("example.com"), ["direct"]);
    assert_eq!(setup.health.tracked_targets(), 0);
}

#[test]
fn an_unreachable_mx_host_does_not_close_the_direct_route() {
    let setup = Setup::with(Vec::new());
    for _ in 0..2 {
        setup.planner.report_mx_host("mx1.example.com", RouteResult::ConnectTimeout);
    }
    assert!(!setup.planner.may_begin_mx_host("mx1.example.com"));
    assert!(setup.planner.may_begin_mx_host("mx2.example.com"));
    assert_eq!(setup.names("example.com"), ["direct"]);
}

#[test]
fn updating_the_relays_replaces_them_all() {
    let setup = Setup::with(vec![relay("old", 1, &["example.com"])]);
    setup.planner.update_relays(vec![relay("new", 1, &["example.com"])]);
    assert_eq!(setup.names("example.com"), ["direct", "new"]);
    setup.planner.update_relays(Vec::new());
    assert_eq!(setup.names("example.com"), ["direct"]);
}
