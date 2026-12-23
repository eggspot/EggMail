use std::collections::HashSet;

use eggmail_storage::options::StorageOptions;
use eggmail_storage::records::{
    DomainStatus, InboundActionKind, InboundActionState, InboundAuthResults, InboundCeilings, InboundDmarcAction,
    InboundDmarcDisposition, InboundDomainConfiguration, InboundDomainSettings, InboundMatchKind,
    InboundMessageQuery, InboundRoute, InboundVerdict, InboundWebhookFormat,
};
use eggmail_storage::rules::inbound_routing::{
    self, InboundLimits, InvalidInboundField, ascii_domain, forward_key, forward_target_domains, has_filter,
    is_postmaster, match_route, matches, retention_cutoff, retention_days, validate_route, validate_settings,
};
use uuid::Uuid;

use crate::harness::{DAY, START, TENANT_A};

const DOMAIN: Uuid = Uuid::from_u128(0xd000_0000_0000_7000_8000_0000_0000_0001);
const ENDPOINT: Uuid = Uuid::from_u128(0xe000_0000_0000_7000_8000_0000_0000_0001);
const GIBIBYTE: i64 = 1 << 30;
const CEILINGS: InboundCeilings = InboundCeilings {
    max_message_bytes: 10_000_000,
    max_messages_per_minute: 100,
    max_messages_per_minute_per_remote: 10,
    max_stored_bytes_per_domain: GIBIBYTE,
    max_stored_bytes_per_tenant: 4 * GIBIBYTE,
    max_retention_days: 30,
};
const OPEN_CEILINGS: InboundCeilings =
    InboundCeilings { max_stored_bytes_per_domain: 0, max_retention_days: 0, ..CEILINGS };

fn route(match_kind: InboundMatchKind, local_part: Option<&str>) -> InboundRoute {
    InboundRoute {
        id: Uuid::from_u128(1),
        tenant_id: TENANT_A,
        domain_id: DOMAIN,
        name: String::new(),
        order: 10,
        enabled: true,
        match_kind,
        local_part: local_part.map(str::to_owned),
        plus_addressing: false,
        action_kind: InboundActionKind::Store,
        webhook_endpoint_id: None,
        webhook_format: InboundWebhookFormat::Json,
        forward_to: Vec::new(),
        created_at: START,
        updated_at: START,
    }
}

fn catch_all() -> InboundRoute {
    route(InboundMatchKind::CatchAll, None)
}

fn acting(action_kind: InboundActionKind, endpoint: Option<Uuid>, forward_to: &[&str]) -> InboundRoute {
    let forward_to = forward_to.iter().map(|target| (*target).to_owned()).collect();
    InboundRoute { action_kind, webhook_endpoint_id: endpoint, forward_to, ..catch_all() }
}

fn forwarding(targets: &[&str]) -> InboundRoute {
    acting(InboundActionKind::Forward, None, targets)
}

fn unset() -> InboundDomainSettings {
    InboundDomainSettings::disabled(DOMAIN, TENANT_A, START)
}

fn settings([bytes, per_minute, per_remote, stored, days]: [i64; 5]) -> InboundDomainSettings {
    InboundDomainSettings {
        enabled: true,
        max_message_bytes: Some(bytes),
        max_messages_per_minute: Some(per_minute),
        max_messages_per_minute_per_remote: Some(per_remote),
        max_stored_bytes: Some(stored),
        retention_days: Some(days),
        ..unset()
    }
}

fn fields(problems: &[InvalidInboundField]) -> Vec<&str> {
    problems.iter().map(|problem| problem.field.as_str()).collect()
}

fn problems_of(route: &InboundRoute) -> Vec<InvalidInboundField> {
    validate_route(route, None, None)
}

#[test]
fn an_address_route_ignores_case_and_a_plus_tag_only_when_asked() {
    for (pattern, local_part, plus_addressing, expected) in [
        ("support", "support", false, true),
        ("support", "SUPPORT", false, true),
        ("support", "support+billing", false, false),
        ("support", "support+billing", true, true),
        ("support", "support+", true, true),
        ("support", "+support", true, false),
        ("support", "supports", true, false),
        ("a+b", "a+b", false, true),
        ("a+b", "a+b", true, true),
        ("a+b", "a+c", true, false),
    ] {
        let route = InboundRoute { plus_addressing, ..route(InboundMatchKind::Address, Some(pattern)) };
        assert_eq!(matches(&route, local_part), expected, "{pattern} {local_part} {plus_addressing}");
    }
}

#[test]
fn a_wildcard_route_matches_any_run_of_characters() {
    let long = format!("{}b", "a".repeat(60_000));
    for (pattern, local_part, expected) in [
        ("billing-*", "billing-eu", true),
        ("billing-*", "billing-", true),
        ("billing-*", "billing", false),
        ("*-bot", "ci-bot", true),
        ("*-bot", "BOT", false),
        ("a*b*c", "aXXbYYc", true),
        ("a*b*c", "abc", true),
        ("a*b*c", "acb", false),
        ("*a*", "banana", true),
        ("a*a*a", "aaaa", true),
        ("a*a*a", "aa", false),
        ("*x", "", false),
        ("a*a*a*c", long.as_str(), false),
    ] {
        let route = route(InboundMatchKind::Wildcard, Some(pattern));
        assert_eq!(matches(&route, local_part), expected, "{pattern}");
    }
}

#[test]
fn a_wildcard_route_with_plus_addressing_also_tries_the_name_without_the_tag() {
    let route = InboundRoute { plus_addressing: true, ..route(InboundMatchKind::Wildcard, Some("sales-*")) };
    assert!(matches(&route, "sales-eu+campaign"));
    assert!(!matches(&route, "sales+eu"));
}

#[test]
fn the_first_enabled_route_that_matches_wins() {
    let named = |name: &str, id: u128, order: i64, route: InboundRoute| InboundRoute {
        id: Uuid::from_u128(id),
        name: name.to_owned(),
        order,
        ..route
    };
    let support = || route(InboundMatchKind::Address, Some("support"));
    let wildcard = || route(InboundMatchKind::Wildcard, Some("sup*"));
    let routes = [
        named("catch-all", 9, 100, catch_all()),
        named("tie-high", 2, 20, wildcard()),
        named("exact", 3, 20, support()),
        InboundRoute { enabled: false, ..named("disabled", 4, 1, support()) },
        named("tie-low", 1, 20, wildcard()),
    ];
    let name_for = |routes: &[InboundRoute], local_part: &str| {
        match_route(routes, local_part).map(|route| route.name.clone())
    };
    assert_eq!(name_for(&routes, "support").as_deref(), Some("tie-low"));
    assert_eq!(name_for(&routes, "other").as_deref(), Some("catch-all"));
    assert_eq!(name_for(&routes[2..4], "other"), None);
    assert_eq!(name_for(&[], "support"), None);
}

#[test]
fn a_message_starts_in_the_state_of_its_action() {
    use InboundActionKind::{Discard, Forward, Gateway, Store, Webhook};
    use InboundActionState::{Done, Pending};

    for (kind, state, stores_body) in [
        (Webhook, Pending, true),
        (Forward, Pending, true),
        (Gateway, Pending, true),
        (Store, Done, true),
        (Discard, Done, false),
    ] {
        assert_eq!((kind.initial_state(), kind.stores_body()), (state, stores_body), "{kind:?}");
    }
}

#[test]
fn a_domain_chooses_its_retention_below_the_ceiling() {
    for (domain, server, ceiling, expected) in [
        (Some(30), 7, 0, 30),
        (None, 7, 0, 7),
        (Some(0), 7, 0, 0),
        (None, 0, 0, 0),
        (None, 7, 5, 5),
        (Some(3), 7, 5, 3),
        (Some(90), 7, 30, 30),
        (Some(0), 7, 30, 30),
        (None, 0, 30, 30),
    ] {
        assert_eq!(retention_days(domain, server, ceiling), expected, "{domain:?} {server} {ceiling}");
    }

    assert_eq!(retention_cutoff(START, 0), None);
    assert_eq!(retention_cutoff(START, 7), Some(START - 7 * DAY));
}

#[test]
fn a_complete_route_is_valid() {
    let address = InboundRoute { plus_addressing: true, ..route(InboundMatchKind::Address, Some("first.last+x")) };
    let wildcard = InboundRoute {
        action_kind: InboundActionKind::Webhook,
        webhook_endpoint_id: Some(ENDPOINT),
        ..route(InboundMatchKind::Wildcard, Some("billing-*"))
    };
    let ten: Vec<String> = (0..10).map(|number| format!("u{number}@example.org")).collect();
    let ten: Vec<&str> = ten.iter().map(String::as_str).collect();
    for route in [
        acting(InboundActionKind::Discard, None, &[]),
        address,
        wildcard,
        forwarding(&["a@example.org", "b@example.net"]),
        forwarding(&ten),
        route(InboundMatchKind::Address, Some(&"a".repeat(64))),
    ] {
        assert_eq!(problems_of(&route), [], "{route:?}");
    }
}

#[test]
fn a_wrong_match_is_reported_on_its_field() {
    use InboundMatchKind::{Address, CatchAll, Wildcard};

    let too_long = "a".repeat(65);
    for (kind, local_part) in [
        (CatchAll, Some("x")),
        (Address, None),
        (Address, Some("")),
        (Address, Some("Upper")),
        (Address, Some("a*b")),
        (Address, Some("a b")),
        (Address, Some("a@b")),
        (Address, Some(too_long.as_str())),
        (Wildcard, Some("plain")),
        (Wildcard, Some("***")),
        (Wildcard, Some("*a*b*c*")),
    ] {
        let problems = problems_of(&route(kind, local_part));
        assert!(fields(&problems).contains(&"localPart"), "{kind:?} {local_part:?}: {problems:?}");
    }

    let tagged = InboundRoute { plus_addressing: true, ..catch_all() };
    assert_eq!(fields(&problems_of(&tagged)), ["plusAddressing"]);
    for name in ["n".repeat(101), "two\nlines".to_owned()] {
        assert_eq!(fields(&problems_of(&InboundRoute { name, ..catch_all() })), ["name"]);
    }
}

#[test]
fn an_action_has_exactly_its_own_target() {
    use InboundActionKind::{Discard, Forward, Store, Webhook};

    let target: &[&str] = &["a@example.org"];
    for (action, endpoint, forward_to, field) in [
        (Webhook, None, [].as_slice(), "webhookEndpointId"),
        (Webhook, Some(Uuid::nil()), &[], "webhookEndpointId"),
        (Webhook, Some(ENDPOINT), target, "forwardTo"),
        (Forward, None, &[], "forwardTo"),
        (Forward, Some(ENDPOINT), target, "webhookEndpointId"),
        (Store, Some(ENDPOINT), &[], "webhookEndpointId"),
        (Discard, None, target, "forwardTo"),
    ] {
        let problems = problems_of(&acting(action, endpoint, forward_to));
        assert_eq!(fields(&problems), [field], "{action:?} {endpoint:?} {forward_to:?}");
    }
}

#[test]
fn forward_targets_are_different_addresses_and_at_most_ten() {
    let problems = problems_of(&forwarding(&["a@example.org", "A@EXAMPLE.org", "not-an-address"]));
    assert_eq!(fields(&problems), ["forwardTo[1]", "forwardTo[2]"]);
    let eleven: Vec<String> = (0..11).map(|number| format!("u{number}@example.org")).collect();
    let eleven: Vec<&str> = eleven.iter().map(String::as_str).collect();
    assert_eq!(fields(&problems_of(&forwarding(&eleven))), ["forwardTo"]);
}

#[test]
fn a_route_does_not_forward_to_its_own_domain_in_any_spelling() {
    let first: &[&str] = &["forwardTo[0]"];
    for (own_domain, targets, expected) in [
        (None, ["a@Example.COM", "b@elsewhere.test"].as_slice(), [].as_slice()),
        (Some("example.com"), &["a@Example.COM", "b@elsewhere.test"], first),
        (Some("example.com"), &["b@elsewhere.test"], &[]),
        (Some("bücher.example"), &["x@xn--bcher-kva.example", "y@elsewhere.test"], first),
        (Some("XN--BCHER-KVA.example."), &["x@bücher.example", "y@elsewhere.test"], first),
        (Some("bücher.example"), &["x@bucher.example"], &[]),
        (Some("own.example"), &["x@bücher.test", "x@xn--bcher-kva.test"], &["forwardTo[1]"]),
    ] {
        let problems = validate_route(&forwarding(targets), own_domain, None);
        assert_eq!(fields(&problems), expected, "{own_domain:?} {targets:?}");
    }
}

#[test]
fn a_forward_to_a_domain_this_server_receives_for_is_a_loop() {
    let route = forwarding(&[
        "a@Second.Example",
        "b@elsewhere.test",
        "c@xn--bcher-kva.example",
        "d@SECOND.example",
    ]);
    assert_eq!(forward_target_domains(&route), ["second.example", "elsewhere.test", "xn--bcher-kva.example"]);
    let received = HashSet::from(["second.example", "xn--bcher-kva.example"].map(str::to_owned));
    let problems = validate_route(&route, Some("own.example"), Some(&received));
    assert_eq!(fields(&problems), ["forwardTo[0]", "forwardTo[2]", "forwardTo[3]"]);
    assert!(problems[0].message.contains("loop"), "{}", problems[0].message);
    let outside = forwarding(&["b@elsewhere.test"]);
    assert_eq!(validate_route(&outside, Some("own.example"), Some(&received)), []);
    assert_eq!(ascii_domain("BüCHER.example."), "xn--bcher-kva.example");
}

#[test]
fn settings_outside_their_range_are_named_in_order() {
    for valid in [unset(), settings([10_000_000, 60, 10, GIBIBYTE, 0]), settings([1024, 1, 1, 0, 36_500])] {
        assert_eq!(validate_settings(&valid, None, None), []);
    }

    let all = [
        "maxMessageBytes",
        "maxMessagesPerMinute",
        "maxMessagesPerMinutePerRemote",
        "maxStoredBytes",
        "retentionDays",
    ];
    for invalid in [settings([10, 0, 20_000, 5, -1]), settings([GIBIBYTE + 1, 100_001, 0, -1, 36_501])] {
        assert_eq!(fields(&validate_settings(&invalid, None, None)), all, "{invalid:?}");
        assert_eq!(fields(&validate_settings(&invalid, Some(&CEILINGS), Some(&[]))), all, "{invalid:?}");
    }
}

#[test]
fn a_tenant_only_lowers_the_limits_of_the_server() {
    let all: &[&str] = &[
        "maxMessageBytes",
        "maxMessagesPerMinute",
        "maxMessagesPerMinutePerRemote",
        "maxStoredBytes",
        "retentionDays",
    ];
    for (settings, ceilings, expected) in [
        (unset(), CEILINGS, [].as_slice()),
        (settings([5_000_000, 50, 5, GIBIBYTE / 2, 14]), CEILINGS, &[]),
        (settings([10_000_000, 100, 10, GIBIBYTE, 30]), CEILINGS, &[]),
        (settings([10_000_001, 101, 11, GIBIBYTE + 1, 31]), CEILINGS, all),
        (settings([5_000_000, 50, 5, 0, 0]), CEILINGS, &["maxStoredBytes", "retentionDays"]),
        (settings([5_000_000, 50, 5, 0, 0]), OPEN_CEILINGS, &[]),
    ] {
        let problems = validate_settings(&settings, Some(&ceilings), None);
        assert_eq!(fields(&problems), expected, "{settings:?}");
    }
}

#[test]
fn only_the_changed_settings_are_held_to_the_ceilings() {
    let stale = settings([20_000_000, 500, 50, 0, 365]);
    assert_eq!(validate_settings(&stale, Some(&CEILINGS), None).len(), 5);
    for (changed, expected) in [
        ([].as_slice(), [].as_slice()),
        (&["retentionDays"], &["retentionDays"]),
        (&["maxMessageBytes", "maxStoredBytes", "dmarcAction"], &["maxMessageBytes", "maxStoredBytes"]),
    ] {
        let problems = validate_settings(&stale, Some(&CEILINGS), Some(changed));
        assert_eq!(fields(&problems), expected, "{changed:?}");
    }
}

#[test]
fn the_effective_limits_never_exceed_the_ceilings() {
    let limits = |settings: &InboundDomainSettings, ceilings: &InboundCeilings| {
        let limits = InboundLimits::new(settings, ceilings, 7);
        [
            limits.max_message_bytes,
            limits.max_messages_per_minute,
            limits.max_messages_per_minute_per_remote,
            limits.max_stored_bytes,
            limits.retention_days,
        ]
    };
    let lower = settings([1_000_000, 10, 2, 1 << 20, 3]);
    let stale = settings([99_000_000, 5000, 500, 0, 0]);
    assert_eq!(limits(&unset(), &CEILINGS), [10_000_000, 100, 10, GIBIBYTE, 7]);
    assert_eq!(limits(&lower, &CEILINGS), [1_000_000, 10, 2, 1 << 20, 3]);
    assert_eq!(limits(&stale, &CEILINGS), [10_000_000, 100, 10, GIBIBYTE, 30]);
    assert_eq!(limits(&stale, &OPEN_CEILINGS), [10_000_000, 100, 10, 0, 0]);
    assert_eq!(limits(&lower, &OPEN_CEILINGS), [1_000_000, 10, 2, 1 << 20, 3]);
}

#[test]
fn the_fingerprint_changes_with_everything_the_receiver_uses() {
    let settings = InboundDomainSettings {
        enabled: true,
        dmarc_action: InboundDmarcAction::Flag,
        retention_days: Some(14),
        ..unset()
    };
    let route = forwarding(&["a@elsewhere.test"]);
    let baseline = InboundDomainConfiguration {
        domain_name: "example.com".to_owned(),
        domain_id: DOMAIN,
        tenant_id: TENANT_A,
        tenant_enabled: true,
        domain_status: DomainStatus::Verified,
        has_mailboxes: false,
        has_linked_servers: false,
        settings,
        routes: vec![route],
    };
    assert_eq!(baseline.etag().len(), 24);
    assert_eq!(baseline.clone().etag(), baseline.etag());
    let changes: [fn(&mut InboundDomainConfiguration); 9] = [
        |changed| changed.settings.retention_days = Some(15),
        |changed| changed.settings.dmarc_action = InboundDmarcAction::Reject,
        |changed| changed.routes[0].forward_to = vec!["b@elsewhere.test".to_owned()],
        |changed| changed.routes[0].order = 11,
        |changed| changed.routes.clear(),
        |changed| changed.domain_status = DomainStatus::Failed,
        |changed| changed.tenant_enabled = false,
        |changed| changed.has_mailboxes = true,
        |changed| changed.has_linked_servers = true,
    ];
    let mut seen = HashSet::from([baseline.etag()]);
    for (number, change) in changes.into_iter().enumerate() {
        let mut changed = baseline.clone();
        change(&mut changed);
        assert!(seen.insert(changed.etag()), "change {number} keeps a fingerprint");
    }
}

#[test]
fn stored_numbers_and_names_never_change() {
    macro_rules! assert_stored {
        ($($kind:ident: $names:expr;)+) => {
            $(for (number, name) in $names.into_iter().enumerate() {
                let value = $kind::ALL[number];
                assert_eq!((value.number(), value.name()), (number as i64, name));
                assert_eq!(($kind::of_number(value.number()), $kind::of_name(name)), (Some(value), Some(value)));
                assert_eq!($kind::of_name(&name.to_uppercase()), None);
            }
            assert_eq!($kind::ALL.len(), $names.len());
            assert_eq!(($kind::of_number(-1), $kind::of_name("")), (None, None));)+
        };
    }

    assert_stored! {
        InboundActionKind: ["webhook", "forward", "store", "discard", "gateway"];
        InboundDmarcAction: ["record_only", "flag", "reject"];
        InboundDmarcDisposition: ["none", "flagged"];
        InboundMatchKind: ["catch_all", "address", "wildcard"];
        InboundActionState: ["pending", "done", "failed"];
        InboundWebhookFormat: ["json", "raw_mime"];
        InboundVerdict: ["none", "pass", "fail", "softfail", "neutral", "temperror", "permerror", "policy"];
    }
}

#[test]
fn a_query_has_a_filter_when_it_narrows_the_mail_of_the_tenant() {
    let text = |text: &str| Some(text.to_owned());
    let all = InboundMessageQuery::of_tenant(TENANT_A);
    let blank =
        InboundMessageQuery { recipient: text("  "), sender: text(""), subject_contains: text(""), ..all.clone() };
    for query in [all.clone(), blank, InboundMessageQuery { limit: 5, cursor: text("abc"), ..all.clone() }] {
        assert!(!has_filter(&query), "{query:?}");
    }

    for query in [
        InboundMessageQuery { domain_id: Some(DOMAIN), ..all.clone() },
        InboundMessageQuery { recipient: text("a@example.com"), ..all.clone() },
        InboundMessageQuery { sender: text("a@example.com"), ..all.clone() },
        InboundMessageQuery { subject_contains: text("x"), ..all.clone() },
        InboundMessageQuery { route_id: Some(DOMAIN), ..all.clone() },
        InboundMessageQuery { action_kind: Some(InboundActionKind::Store), ..all.clone() },
        InboundMessageQuery { action_state: Some(InboundActionState::Failed), ..all.clone() },
        InboundMessageQuery { dmarc: Some(InboundVerdict::Fail), ..all.clone() },
        InboundMessageQuery { dmarc_flagged: Some(false), ..all.clone() },
        InboundMessageQuery { from: Some(START), ..all.clone() },
        InboundMessageQuery { to: Some(START), ..all },
    ] {
        assert!(has_filter(&query), "{query:?}");
    }
}

#[test]
fn postmaster_is_recognized_in_any_case() {
    for (local_part, expected) in
        [("postmaster", true), ("PostMaster", true), ("postmaster+x", false), ("abuse", false), ("", false)]
    {
        assert_eq!(is_postmaster(local_part), expected, "{local_part}");
    }
}

#[test]
fn the_key_of_a_forward_depends_only_on_the_received_message() {
    let id = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_00aa);
    assert_eq!(forward_key(id), "inbound:019000000000700080000000000000aa");
}

#[test]
fn a_message_that_was_not_checked_has_no_verdict() {
    let results = InboundAuthResults::NOT_CHECKED;
    for verdict in [results.spf, results.spf_helo, results.dkim, results.dmarc, results.arc] {
        assert_eq!(verdict, InboundVerdict::None);
    }
}

#[test]
fn the_retention_of_the_server_is_kept_by_default() {
    let days = i64::from(StorageOptions::default().inbound.retention_days);
    assert_eq!(InboundLimits::new(&unset(), &CEILINGS, days).retention_days, 7);
    assert_eq!(inbound_routing::MAX_FORWARD_TARGETS, 10);
}
