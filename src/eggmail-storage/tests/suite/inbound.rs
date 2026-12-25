use std::collections::HashMap;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::records::{
    AcceptedMessage, ClaimedInboundAction, Domain, DomainRemoval, DomainStatus, ForwardBacklog, HeldGatewayMail,
    InboundActionKind, InboundActionOutcome, InboundActionProgress, InboundActionState, InboundAuthResults,
    InboundClaimLimits, InboundDmarcAction, InboundDmarcDisposition, InboundDomainSettings, InboundMatchKind,
    InboundMessage, InboundMessageDraft, InboundMessageQuery, InboundRetryResult, InboundRoute, InboundUsage,
    InboundVerdict, InboundWebhookFormat, MessageSource, StoredBody, Tenant,
};
use eggmail_storage::rules::inbound_routing;
use eggmail_storage::{ConflictReason, StorageErrorKind};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::configuration::{domain, tenant};
use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, only, sorted, together};
use crate::mailboxes::add_mailbox;

const OWNER: &str = "worker-1";
const SECOND: Duration = Duration::from_secs(1);

pub(crate) async fn add_receiving_domain(store: &TestStore, tenant_id: Uuid, name: &str) -> Domain {
    if store.config.tenant(tenant_id).await.expect("readable").is_none() {
        let name = if tenant_id == TENANT_A { "Acme" } else { "Beta" };
        store.config.upsert_tenant(&tenant(tenant_id, name)).await.expect("the tenant is saved");
    }

    let domain = Domain { status: DomainStatus::Verified, ..domain(name, tenant_id) };
    store.config.upsert_domain(&domain).await.expect("the domain is saved");
    domain
}

pub(crate) fn passed() -> InboundAuthResults {
    InboundAuthResults {
        spf: InboundVerdict::Pass,
        spf_domain: Some("sender.test".to_owned()),
        dkim: InboundVerdict::Pass,
        dkim_domain: Some("sender.test".to_owned()),
        dmarc: InboundVerdict::Pass,
        dmarc_policy: Some("reject".to_owned()),
        ..InboundAuthResults::NOT_CHECKED
    }
}

pub(crate) fn inbound(
    store: &TestStore,
    domain: &Domain,
    kind: InboundActionKind,
    received_at: OffsetDateTime,
) -> InboundMessageDraft {
    InboundMessageDraft {
        id: ids::new_id_at(received_at),
        tenant_id: domain.tenant_id,
        domain_id: domain.id,
        domain: domain.name.clone(),
        received_at,
        remote_address: "203.0.113.9".to_owned(),
        helo: Some("mail.sender.test".to_owned()),
        tls_used: true,
        envelope_from: "Alice@Sender.Test".to_owned(),
        envelope_to: "Support@Example.com".to_owned(),
        subject: Some("Hello".to_owned()),
        auth: passed(),
        disposition: InboundDmarcDisposition::None,
        route_id: Some(Uuid::from_u128(7)),
        action_kind: kind,
        raw: store.raw(1500),
        note: None,
    }
}

fn received(store: &TestStore, domain: &Domain, kind: InboundActionKind) -> InboundMessageDraft {
    inbound(store, domain, kind, store.now())
}

async fn receive(store: &TestStore, draft: InboundMessageDraft) -> InboundMessageDraft {
    store.inbound.accept(vec![draft.clone()]).await.expect("the message is accepted");
    draft
}

async fn receive_each_second(store: &TestStore, domain: &Domain, count: usize) -> Vec<Uuid> {
    let mut received_ids = Vec::new();
    for _ in 0..count {
        received_ids.push(receive(store, received(store, domain, InboundActionKind::Webhook)).await.id);
        store.clock.advance(SECOND);
    }

    received_ids
}

pub(crate) async fn stored(store: &TestStore, id: Uuid) -> Option<InboundMessage> {
    store.inbound.message(TENANT_A, id).await.expect("the message is readable")
}

async fn existing(store: &TestStore, id: Uuid) -> InboundMessage {
    stored(store, id).await.expect("the message exists")
}

async fn body(store: &TestStore, tenant_id: Uuid, id: Uuid) -> Option<StoredBody> {
    store.inbound.raw(tenant_id, id).await.expect("the body is readable")
}

async fn found(store: &TestStore, query: InboundMessageQuery) -> Vec<Uuid> {
    let page = store.inbound.search(&query).await.expect("the search is answered");
    page.items.into_iter().map(|message| message.id).collect()
}

fn of_tenant_a() -> InboundMessageQuery {
    InboundMessageQuery::of_tenant(TENANT_A)
}

async fn claim_fairly(
    store: &TestStore,
    owner: &str,
    max: usize,
    limits: InboundClaimLimits,
) -> Vec<ClaimedInboundAction> {
    store.inbound.claim_actions(owner, max, store.now(), MINUTE, &limits).await.expect("actions are claimed")
}

async fn claim_at(store: &TestStore, owner: &str, now: OffsetDateTime) -> Vec<ClaimedInboundAction> {
    let limits = InboundClaimLimits::default();
    store.inbound.claim_actions(owner, 10, now, MINUTE, &limits).await.expect("actions are claimed")
}

async fn claim_all(store: &TestStore, owner: &str) -> Vec<Uuid> {
    let mut claimed = Vec::new();
    loop {
        let batch = claim_fairly(store, owner, 7, InboundClaimLimits::default()).await;
        if batch.is_empty() {
            return claimed;
        }

        claimed.extend(claimed_ids(&batch));
    }
}

async fn claim(store: &TestStore) -> Vec<ClaimedInboundAction> {
    claim_at(store, OWNER, store.now()).await
}

fn claimed_ids(claimed: &[ClaimedInboundAction]) -> Vec<Uuid> {
    claimed.iter().map(|action| action.message.id).collect()
}

fn claimed_of(claimed: &[ClaimedInboundAction], tenant_id: Uuid) -> Vec<Uuid> {
    let of_tenant = claimed.iter().filter(|action| action.message.tenant_id == tenant_id);
    of_tenant.map(|action| action.message.id).collect()
}

fn outcome(store: &TestStore, progress: InboundActionProgress) -> InboundActionOutcome {
    InboundActionOutcome::new(progress, store.now())
}

fn done(store: &TestStore) -> InboundActionOutcome {
    outcome(store, InboundActionProgress::Done)
}

fn failed(store: &TestStore, error: &str) -> InboundActionOutcome {
    InboundActionOutcome { error: Some(error.to_owned()), ..outcome(store, InboundActionProgress::Failed) }
}

async fn complete(store: &TestStore, id: Uuid, owner: &str, outcome: InboundActionOutcome) -> bool {
    store.inbound.complete_action(id, owner, outcome).await.expect("the outcome is answered")
}

async fn retry(store: &TestStore, id: Uuid) -> InboundRetryResult {
    store.inbound.retry(TENANT_A, id, store.now()).await.expect("the retry is answered")
}

async fn extend(store: &TestStore, id: Uuid, owner: &str, until: OffsetDateTime) -> bool {
    store.inbound.extend_lease(id, owner, until).await.expect("the lease is answered")
}

async fn release(store: &TestStore, owner: &str) -> u64 {
    store.inbound.release_owned_leases(owner).await.expect("the leases are released")
}

async fn usage(store: &TestStore, tenant_id: Option<Uuid>, domain_id: Option<Uuid>) -> InboundUsage {
    store.inbound.usage(tenant_id, domain_id).await.expect("the usage is readable")
}

async fn erase(store: &TestStore, query: InboundMessageQuery) -> u64 {
    store.inbound.delete_matching(&query).await.expect("the messages are erased")
}

pub(crate) fn settings(store: &TestStore, domain: &Domain) -> InboundDomainSettings {
    InboundDomainSettings { enabled: true, ..InboundDomainSettings::disabled(domain.id, domain.tenant_id, store.now()) }
}

pub(crate) async fn keep_for(store: &TestStore, domain: &Domain, retention_days: i64) {
    let settings = InboundDomainSettings { retention_days: Some(retention_days), ..settings(store, domain) };
    store.config.upsert_inbound_settings(&settings).await.expect("the settings are saved");
}

pub(crate) fn route(domain: &Domain, name: &str, order: i64) -> InboundRoute {
    InboundRoute {
        id: ids::new_id(),
        tenant_id: domain.tenant_id,
        domain_id: domain.id,
        name: name.to_owned(),
        order,
        enabled: true,
        match_kind: InboundMatchKind::CatchAll,
        local_part: None,
        plus_addressing: false,
        action_kind: InboundActionKind::Store,
        webhook_endpoint_id: None,
        webhook_format: InboundWebhookFormat::Json,
        forward_to: Vec::new(),
        created_at: START,
        updated_at: START,
    }
}

fn address_route(domain: &Domain, name: &str, order: i64, local_part: &str) -> InboundRoute {
    InboundRoute {
        match_kind: InboundMatchKind::Address,
        local_part: Some(local_part.to_owned()),
        ..route(domain, name, order)
    }
}

pub(crate) fn to_webhook(route: InboundRoute, endpoint_id: Uuid) -> InboundRoute {
    InboundRoute { action_kind: InboundActionKind::Webhook, webhook_endpoint_id: Some(endpoint_id), ..route }
}

async fn save_routes(store: &TestStore, routes: &[&InboundRoute]) {
    for route in routes {
        store.config.upsert_inbound_route(route).await.expect("the route is saved");
    }
}

async fn routes(store: &TestStore, domain: &Domain) -> Vec<InboundRoute> {
    store.config.inbound_routes(domain.id).await.expect("the routes are readable")
}

fn names(routes: &[InboundRoute]) -> Vec<&str> {
    routes.iter().map(|route| route.name.as_str()).collect()
}

async fn with_retention(store: TestStore, retention_days: u32, max_retention_days: u32) -> TestStore {
    store
        .reopen_with(|options| {
            options.inbound.retention_days = retention_days;
            options.inbound.max_retention_days = max_retention_days;
        })
        .await
}

async fn expire(store: &TestStore) -> u64 {
    let reports = store.maintain().await;
    only(reports.into_iter().filter(|report| report.job == "inbound_retention").collect()).rows
}

on_every_store! {
    async fn settings_are_stored_and_replaced(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let read = async || store.config.inbound_settings(domain.id).await.expect("readable");
        assert_eq!(read().await, None);
        let first = InboundDomainSettings {
            dmarc_action: InboundDmarcAction::Flag,
            max_message_bytes: Some(5_000_000),
            max_messages_per_minute: Some(100),
            max_messages_per_minute_per_remote: Some(10),
            max_stored_bytes: Some(1 << 30),
            retention_days: Some(30),
            ..settings(&store, &domain)
        };
        let second = InboundDomainSettings {
            enabled: false,
            dmarc_action: InboundDmarcAction::Reject,
            max_message_bytes: None,
            retention_days: Some(0),
            updated_at: START + 5 * MINUTE,
            ..first.clone()
        };
        for settings in [first, second] {
            store.config.upsert_inbound_settings(&settings).await.expect("the settings are saved");
            assert_eq!(read().await, Some(settings));
        }
    }

    async fn settings_and_routes_need_a_domain_of_their_tenant(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let other = add_receiving_domain(&store, TENANT_B, "example.net").await;
        let own_settings = settings(&store, &domain);
        for settings in [
            InboundDomainSettings { domain_id: ids::new_id(), ..own_settings.clone() },
            InboundDomainSettings { tenant_id: TENANT_B, ..own_settings },
        ] {
            let refused = store.config.upsert_inbound_settings(&settings).await;
            assert!(refused.expect_err("the domain is missing").is_conflict());
        }

        let own_route = route(&domain, "r", 100);
        save_routes(&store, &[&own_route]).await;
        for route in [
            InboundRoute { id: ids::new_id(), tenant_id: TENANT_B, ..own_route.clone() },
            InboundRoute { id: ids::new_id(), domain_id: ids::new_id(), ..own_route.clone() },
            InboundRoute { id: own_route.id, ..route(&other, "r", 100) },
        ] {
            let refused = store.config.upsert_inbound_route(&route).await;
            assert!(refused.expect_err("the route is refused").is_conflict());
        }

        let kept = store.config.inbound_route(TENANT_A, own_route.id).await.expect("readable");
        assert_eq!(kept, Some(own_route));
    }

    async fn routes_are_listed_in_evaluation_order(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let endpoint_id = store.add_endpoint(TENANT_A, true, &["*"]).await;
        let catch_all =
            InboundRoute { action_kind: InboundActionKind::Discard, ..route(&domain, "catch-all", 1000) };
        let hook = InboundRoute {
            match_kind: InboundMatchKind::Wildcard,
            plus_addressing: true,
            webhook_format: InboundWebhookFormat::RawMime,
            ..to_webhook(address_route(&domain, "hook", 20, "billing-*"), endpoint_id)
        };
        let forward = InboundRoute {
            id: Uuid::from_u128(11),
            action_kind: InboundActionKind::Forward,
            forward_to: vec!["a@example.org".to_owned(), "b@example.org".to_owned()],
            ..address_route(&domain, "forward", 10, "support")
        };
        let same_order = InboundRoute { id: Uuid::from_u128(10), ..address_route(&domain, "same-order", 10, "sales") };
        save_routes(&store, &[&catch_all, &hook, &forward, &same_order]).await;
        let listed = routes(&store, &domain).await;
        assert_eq!(listed, [same_order, forward, hook, catch_all]);
        for (local_part, expected) in [("sales", "same-order"), ("nobody", "catch-all")] {
            let matched = inbound_routing::match_route(&listed, local_part).expect("a route matches");
            assert_eq!(matched.name, expected);
        }
    }

    async fn a_route_is_replaced_and_deleted_only_by_its_tenant(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let first = address_route(&domain, "one", 100, "info");
        let changed = InboundRoute {
            name: "two".to_owned(),
            enabled: false,
            order: 5,
            updated_at: START + MINUTE,
            ..first.clone()
        };
        save_routes(&store, &[&first, &changed]).await;
        assert_eq!(routes(&store, &domain).await, [changed]);
        assert_eq!(store.config.inbound_route(TENANT_B, first.id).await.expect("readable"), None);
        for (tenant_id, expected) in [(TENANT_B, false), (TENANT_A, true), (TENANT_A, false)] {
            let deleted = store.config.delete_inbound_route(tenant_id, first.id).await;
            assert_eq!(deleted.expect("the change is answered"), expected);
        }

        assert!(routes(&store, &domain).await.is_empty());
    }

    async fn the_routes_of_a_webhook_endpoint_are_found(store) {
        let ours = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let theirs = add_receiving_domain(&store, TENANT_B, "example.net").await;
        let endpoint_id = store.add_endpoint(TENANT_A, true, &["*"]).await;
        let other_endpoint_id = store.add_endpoint(TENANT_B, true, &["*"]).await;
        let one = to_webhook(address_route(&ours, "one", 100, "x"), endpoint_id);
        let two = to_webhook(address_route(&ours, "two", 200, "y"), endpoint_id);
        let unrelated = to_webhook(route(&theirs, "unrelated", 100), other_endpoint_id);
        save_routes(&store, &[&one, &two, &unrelated, &address_route(&ours, "store", 300, "z")]).await;
        let using = async |id| store.config.inbound_routes_using_webhook_endpoint(id).await.expect("readable");
        assert_eq!(using(endpoint_id).await, [one, two]);
        assert!(using(ids::new_id()).await.is_empty());
    }

    async fn a_webhook_route_names_an_endpoint_of_its_tenant(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let ours = store.add_endpoint(TENANT_A, true, &["*"]).await;
        let theirs = store.add_endpoint(TENANT_B, true, &["*"]).await;
        for endpoint_id in [ids::new_id(), theirs] {
            let refused = store.config.upsert_inbound_route(&to_webhook(route(&domain, "r", 100), endpoint_id)).await;
            let error = refused.expect_err("the endpoint is missing");
            assert_eq!(error.conflict_reason(), Some(ConflictReason::WebhookEndpointMissing));
        }

        assert!(routes(&store, &domain).await.is_empty());
        save_routes(&store, &[&to_webhook(route(&domain, "r", 100), ours)]).await;
    }

    async fn a_webhook_endpoint_with_a_route_stays(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let endpoint_id = store.add_endpoint(TENANT_A, true, &["*"]).await;
        let hook = to_webhook(route(&domain, "hook", 100), endpoint_id);
        save_routes(&store, &[&hook]).await;
        let delete = async |tenant_id| store.config.delete_webhook_endpoint(tenant_id, endpoint_id).await;
        let is_stored =
            async || store.config.webhook_endpoint(endpoint_id).await.expect("readable").is_some();
        let error = delete(TENANT_A).await.expect_err("a route uses the endpoint");
        assert_eq!(error.conflict_reason(), Some(ConflictReason::WebhookEndpointInUse));
        delete(TENANT_B).await.expect("nothing of this tenant is deleted");
        assert!(is_stored().await);
        store.config.delete_inbound_route(TENANT_A, hook.id).await.expect("the route is deleted");
        delete(TENANT_A).await.expect("the endpoint is deleted");
        assert!(!is_stored().await);
    }

    async fn the_receiving_configuration_lists_enabled_domains_with_enabled_routes(store) {
        let on = add_receiving_domain(&store, TENANT_A, "on.example").await;
        let off = add_receiving_domain(&store, TENANT_A, "off.example").await;
        add_receiving_domain(&store, TENANT_A, "never.example").await;
        let disabled_tenant = Tenant { enabled: false, ..tenant(TENANT_B, "Beta") };
        store.config.upsert_tenant(&disabled_tenant).await.expect("the tenant is saved");
        let pending = domain("pending.example", TENANT_B);
        store.config.upsert_domain(&pending).await.expect("the domain is saved");
        let on_settings = InboundDomainSettings {
            dmarc_action: InboundDmarcAction::Reject,
            retention_days: Some(14),
            ..settings(&store, &on)
        };
        let pending_settings = settings(&store, &pending);
        let off_settings = InboundDomainSettings { enabled: false, ..settings(&store, &off) };
        for settings in [&on_settings, &pending_settings, &off_settings] {
            store.config.upsert_inbound_settings(settings).await.expect("the settings are saved");
        }

        let late = route(&on, "late", 900);
        let early = address_route(&on, "early", 10, "a");
        let disabled = InboundRoute { enabled: false, ..address_route(&on, "disabled", 20, "b") };
        save_routes(&store, &[&late, &early, &disabled, &route(&off, "ignored", 1)]).await;
        let domains = store.config.receiving_domains(store.now()).await.expect("readable");
        let [first, second] = domains.as_slice() else { panic!("{domains:?}") };
        assert_eq!((first.domain_name.as_str(), first.domain_id, first.tenant_id), ("on.example", on.id, TENANT_A));
        assert_eq!((first.tenant_enabled, first.domain_status), (true, DomainStatus::Verified));
        assert_eq!((&first.settings, names(&first.routes)), (&on_settings, vec!["early", "late"]));
        assert_eq!((second.domain_name.as_str(), &second.settings), ("pending.example", &pending_settings));
        assert_eq!((second.tenant_enabled, second.domain_status), (false, DomainStatus::Pending));
        assert!(second.routes.is_empty());
    }

    async fn a_domain_with_a_mailbox_receives_mail_without_settings_or_routes(store) {
        for name in ["both.example", "deleted.example", "mailbox.example", "none.example"] {
            add_receiving_domain(&store, TENANT_A, name).await;
        }

        let both = store.config.find_domain("both.example").await.expect("readable").expect("the domain exists");
        store.config.upsert_inbound_settings(&settings(&store, &both)).await.expect("the settings are saved");
        add_mailbox(&store, "anna@mailbox.example", &["anna@both.example"]).await;
        let deleted = add_mailbox(&store, "gone@deleted.example", &[]).await;
        assert!(store.config.has_mailboxes(deleted.domain_id).await.expect("readable"));
        assert!(store.config.delete_mailbox(deleted.id, store.now()).await.expect("the mailbox is deleted"));
        assert!(!store.config.has_mailboxes(deleted.domain_id).await.expect("readable"));

        let domains = store.config.receiving_domains(store.now()).await.expect("readable");
        let seen = domains.iter().map(|domain| (&*domain.domain_name, domain.settings.enabled, domain.has_mailboxes));
        assert_eq!(seen.collect::<Vec<_>>(), [("both.example", true, true), ("mailbox.example", false, true)]);
    }

    async fn a_deleted_domain_keeps_its_received_mail(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let catch_all = route(&domain, "all", 1);
        store.config.upsert_inbound_settings(&settings(&store, &domain)).await.expect("saved");
        save_routes(&store, &[&catch_all]).await;
        let kept = receive(&store, received(&store, &domain, InboundActionKind::Store)).await;
        let removal = store.config.delete_domain(domain.id, false).await.expect("the removal is answered");
        assert_eq!(removal, DomainRemoval::Removed);
        assert_eq!(store.config.inbound_settings(domain.id).await.expect("readable"), None);
        assert!(routes(&store, &domain).await.is_empty());
        assert!(store.config.receiving_domains(store.now()).await.expect("readable").is_empty());
        assert!(stored(&store, kept.id).await.is_some());
    }

    async fn a_message_is_normalized_and_starts_in_the_state_of_its_action(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let auth = InboundAuthResults {
            spf: InboundVerdict::SoftFail,
            dkim: InboundVerdict::None,
            dkim_domain: None,
            dmarc: InboundVerdict::Fail,
            dmarc_policy: Some("quarantine".to_owned()),
            arc: InboundVerdict::Pass,
            ..passed()
        };
        let webhook = InboundMessageDraft {
            auth: auth.clone(),
            disposition: InboundDmarcDisposition::Flagged,
            subject: Some("Hel\u{1}lo\r\nthere".to_owned()),
            ..received(&store, &domain, InboundActionKind::Webhook)
        };
        let forward = received(&store, &domain, InboundActionKind::Forward);
        let kept = received(&store, &domain, InboundActionKind::Store);
        let discarded =
            InboundMessageDraft { subject: None, ..received(&store, &domain, InboundActionKind::Discard) };
        let drafts = vec![webhook.clone(), forward.clone(), kept.clone(), discarded.clone()];
        store.inbound.accept(drafts).await.expect("the messages are accepted");
        let expected = InboundMessage {
            id: webhook.id,
            tenant_id: TENANT_A,
            domain_id: domain.id,
            domain: "example.com".to_owned(),
            received_at: START,
            remote_address: "203.0.113.9".to_owned(),
            helo: Some("mail.sender.test".to_owned()),
            tls_used: true,
            envelope_from: "alice@sender.test".to_owned(),
            envelope_to: "support@example.com".to_owned(),
            subject: Some("Hello there".to_owned()),
            size: 1500,
            auth,
            disposition: InboundDmarcDisposition::Flagged,
            route_id: webhook.route_id,
            action_kind: InboundActionKind::Webhook,
            action_state: InboundActionState::Pending,
            action_attempts: 0,
            action_next_attempt_at: Some(START),
            action_finished_at: None,
            action_last_error: None,
            action_note: None,
            forward_message_id: None,
            has_raw: true,
            retry_generation: 0,
        };
        assert_eq!(existing(&store, webhook.id).await, expected);
        for (draft, state, has_raw) in [
            (&forward, InboundActionState::Pending, true),
            (&kept, InboundActionState::Done, true),
            (&discarded, InboundActionState::Done, false),
        ] {
            let message = existing(&store, draft.id).await;
            assert_eq!((message.action_state, message.has_raw, message.size), (state, has_raw, 1500));
            assert_eq!(message.action_finished_at.is_some(), state == InboundActionState::Done);
            assert_eq!(message.action_next_attempt_at.is_some(), state == InboundActionState::Pending);
            let expected = has_raw.then(|| StoredBody::Inline(draft.raw.clone()));
            assert_eq!(body(&store, TENANT_A, draft.id).await, expected);
        }
    }

    async fn a_transaction_stores_all_its_recipients_or_none(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let first = received(&store, &domain, InboundActionKind::Webhook);
        let second = received(&store, &domain, InboundActionKind::Webhook);
        store.inbound.accept(vec![first.clone(), second]).await.expect("the messages are accepted");
        let fresh = received(&store, &domain, InboundActionKind::Webhook);
        let duplicate =
            InboundMessageDraft { id: first.id, ..received(&store, &domain, InboundActionKind::Webhook) };
        let refused = store.inbound.accept(vec![fresh, duplicate]).await;
        assert!(refused.expect_err("the id is taken").is_conflict());
        assert_eq!(found(&store, of_tenant_a()).await.len(), 2);
        let wrong_id =
            InboundMessageDraft { id: Uuid::nil(), ..received(&store, &domain, InboundActionKind::Store) };
        for invalid in [Vec::new(), vec![wrong_id]] {
            let error = store.inbound.accept(invalid).await.expect_err("the transaction is refused");
            assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
        }
    }

    async fn a_message_is_visible_only_to_its_tenant(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let other = add_receiving_domain(&store, TENANT_B, "other.test").await;
        let ours = receive(&store, received(&store, &domain, InboundActionKind::Store)).await;
        let theirs = receive(&store, received(&store, &other, InboundActionKind::Store)).await;
        assert_eq!(store.inbound.message(TENANT_B, ours.id).await.expect("readable"), None);
        assert_eq!(body(&store, TENANT_B, ours.id).await, None);
        assert!(!store.inbound.delete(TENANT_B, ours.id).await.expect("answered"));
        let retried = store.inbound.retry(TENANT_B, ours.id, store.now()).await.expect("answered");
        assert_eq!(retried, InboundRetryResult::NotFound);
        assert_eq!(found(&store, of_tenant_a()).await, [ours.id]);
        assert_eq!(found(&store, InboundMessageQuery::of_tenant(TENANT_B)).await, [theirs.id]);
        assert!(found(&store, InboundMessageQuery { domain_id: Some(other.id), ..of_tenant_a() }).await.is_empty());
        assert!(body(&store, TENANT_A, ours.id).await.is_some());
    }

    async fn a_search_filters_and_pages_the_newest_first(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let second_domain = add_receiving_domain(&store, TENANT_A, "example.net").await;
        let (route_one, route_two) = (ids::new_id(), ids::new_id());
        let mut messages = Vec::new();
        for index in 0..6 {
            store.clock.advance(MINUTE);
            let is_even = index % 2 == 0;
            let kind = if is_even { InboundActionKind::Webhook } else { InboundActionKind::Store };
            let draft = InboundMessageDraft {
                route_id: Some(if is_even { route_one } else { route_two }),
                envelope_to: if index < 3 { "sales@example.com" } else { "info@example.com" }.to_owned(),
                envelope_from: if index == 5 { "Bob@Other.Test" } else { "alice@sender.test" }.to_owned(),
                subject: Some(if index == 4 { "Invoice 42".to_owned() } else { format!("Hello {index}") }),
                ..received(&store, &domain, kind)
            };
            messages.push(receive(&store, draft).await);
        }

        store.clock.advance(MINUTE);
        let flagged = InboundMessageDraft {
            route_id: Some(route_one),
            auth: InboundAuthResults { dmarc: InboundVerdict::Fail, ..passed() },
            disposition: InboundDmarcDisposition::Flagged,
            ..received(&store, &second_domain, InboundActionKind::Webhook)
        };
        messages.push(receive(&store, flagged).await);
        let text = |text: &str| Some(text.to_owned());
        for (query, expected) in [
            (of_tenant_a(), vec![6, 5, 4, 3, 2, 1, 0]),
            (InboundMessageQuery { domain_id: Some(second_domain.id), ..of_tenant_a() }, vec![6]),
            (InboundMessageQuery { recipient: text(" Sales@EXAMPLE.com "), ..of_tenant_a() }, vec![2, 1, 0]),
            (InboundMessageQuery { sender: text("BOB@other.test"), ..of_tenant_a() }, vec![5]),
            (InboundMessageQuery { subject_contains: text("voice 4"), ..of_tenant_a() }, vec![4]),
            (InboundMessageQuery { subject_contains: text("INVOICE"), ..of_tenant_a() }, vec![4]),
            (InboundMessageQuery { subject_contains: text("%"), ..of_tenant_a() }, vec![]),
            (InboundMessageQuery { route_id: Some(route_two), ..of_tenant_a() }, vec![5, 3, 1]),
            (InboundMessageQuery { action_kind: Some(InboundActionKind::Store), ..of_tenant_a() }, vec![5, 3, 1]),
            (
                InboundMessageQuery { action_state: Some(InboundActionState::Pending), ..of_tenant_a() },
                vec![6, 4, 2, 0],
            ),
            (InboundMessageQuery { dmarc: Some(InboundVerdict::Fail), ..of_tenant_a() }, vec![6]),
            (InboundMessageQuery { dmarc_flagged: Some(true), ..of_tenant_a() }, vec![6]),
            (InboundMessageQuery { dmarc_flagged: Some(false), ..of_tenant_a() }, vec![5, 4, 3, 2, 1, 0]),
            (
                InboundMessageQuery {
                    from: Some(messages[2].received_at),
                    to: Some(messages[4].received_at),
                    ..of_tenant_a()
                },
                vec![3, 2],
            ),
        ] {
            let expected: Vec<Uuid> = expected.into_iter().map(|index: usize| messages[index].id).collect();
            assert_eq!(found(&store, query.clone()).await, expected, "{query:?}");
        }

        let mut paged = Vec::new();
        let mut query = InboundMessageQuery { limit: 3, ..of_tenant_a() };
        for expected in [3, 3, 1] {
            let page = store.inbound.search(&query).await.expect("the search is answered");
            assert_eq!(page.items.len(), expected);
            paged.extend(page.items.into_iter().map(|message| message.id));
            query.cursor = page.next_cursor;
        }

        assert_eq!((paged, query.cursor), (found(&store, of_tenant_a()).await, None));
        assert!(found(&store, InboundMessageQuery { cursor: text("not a cursor"), ..of_tenant_a() }).await.is_empty());
    }

    async fn a_search_page_is_never_larger_than_200(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let drafts = (0..205).map(|index| {
            let received_at = START + Duration::from_millis(index);
            inbound(&store, &domain, InboundActionKind::Store, received_at)
        });
        store.inbound.accept(drafts.collect()).await.expect("the messages are accepted");
        let query = InboundMessageQuery { limit: 1000, ..of_tenant_a() };
        let page = store.inbound.search(&query).await.expect("the search is answered");
        assert_eq!(page.items.len(), 200);
        assert_eq!(found(&store, InboundMessageQuery { cursor: page.next_cursor, ..query }).await.len(), 5);
    }

    async fn a_subject_search_is_literal_and_folds_only_ascii_letters(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let subjects = [
            "100% sure",
            "1000 sure",
            "file_name.txt",
            "fileXname.txt",
            r"C:\temp\x",
            "\u{c4}pfel Test",
            "\u{c4}PFEL",
        ];
        for subject in subjects {
            let draft = InboundMessageDraft {
                subject: Some(subject.to_owned()),
                ..received(&store, &domain, InboundActionKind::Store)
            };
            receive(&store, draft).await;
        }

        for (term, expected) in [
            ("0% s", vec![subjects[0]]),
            ("%", vec![subjects[0]]),
            ("e_n", vec![subjects[2]]),
            (r"\temp", vec![subjects[4]]),
            ("1000", vec![subjects[1]]),
            ("nothing like it", vec![]),
            ("\u{c4}pfel", vec![subjects[5], subjects[6]]),
            ("\u{c4}PFEL te", vec![subjects[5]]),
            ("\u{e4}pfel", vec![]),
            ("FILEXNAME", vec![subjects[3]]),
        ] {
            let query = InboundMessageQuery { subject_contains: Some(term.to_owned()), ..of_tenant_a() };
            let page = store.inbound.search(&query).await.expect("the search is answered");
            let subjects = page.items.iter().filter_map(|message| message.subject.as_deref());
            assert_eq!(sorted(subjects), sorted(expected), "{term}");
        }
    }

    async fn text_of_the_client_is_cleaned_and_bounded(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let hostile = InboundMessageDraft {
            helo: Some(format!("mail.\u{1}sender\r\n.test{}", "x".repeat(400))),
            remote_address: "203.0.113.9\0".to_owned(),
            auth: InboundAuthResults {
                spf_domain: Some("d".repeat(300)),
                dkim_domain: Some("sender\u{7}.test".to_owned()),
                dmarc_policy: Some(" reject\n ".to_owned()),
                ..passed()
            },
            ..received(&store, &domain, InboundActionKind::Store)
        };
        let message = existing(&store, receive(&store, hostile).await.id).await;
        let helo = message.helo.expect("the name is kept");
        assert!(helo.len() == 255 && helo.starts_with("mail.sender.testx"), "{helo}");
        assert_eq!(message.remote_address, "203.0.113.9");
        assert_eq!(message.auth.spf_domain, Some("d".repeat(255)));
        assert_eq!(message.auth.dkim_domain.as_deref(), Some("sender.test"));
        assert_eq!(message.auth.dmarc_policy.as_deref(), Some("reject"));

        let deceptive = InboundMessageDraft {
            subject: Some("invoice \u{202e}fdp.exe\u{2028}second line\u{2029}third".to_owned()),
            helo: Some("good\u{202e}.test\u{2066}\u{2028}".to_owned()),
            envelope_from: format!("{}@sender.test", "A".repeat(400)),
            ..received(&store, &domain, InboundActionKind::Store)
        };
        let message = existing(&store, receive(&store, deceptive).await.id).await;
        assert_eq!(message.helo.as_deref(), Some("good.test"));
        assert_eq!(message.subject.as_deref(), Some("invoice fdp.exe second line third"));
        assert_eq!(message.envelope_from, "a".repeat(320));
    }

    async fn due_actions_are_claimed_oldest_first_with_their_body(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let pending = async |received_at| {
            receive(&store, inbound(&store, &domain, InboundActionKind::Webhook, received_at)).await
        };
        let late = pending(START + 10 * MINUTE).await;
        let second = pending(START - MINUTE).await;
        let first = pending(START - 2 * MINUTE).await;
        for kind in [InboundActionKind::Store, InboundActionKind::Discard] {
            receive(&store, received(&store, &domain, kind)).await;
        }

        let limits = InboundClaimLimits::default();
        let claimed = store.inbound.claim_actions(OWNER, 10, START, HOUR, &limits).await.expect("claimed");
        assert_eq!(claimed_ids(&claimed), [first.id, second.id]);
        for (action, draft) in claimed.iter().zip([&first, &second]) {
            assert_eq!(action.raw, Some(StoredBody::Inline(draft.raw.clone())));
            assert_eq!(action.message.action_state, InboundActionState::Pending);
        }

        assert!(claim(&store).await.is_empty());
        assert_eq!(claimed_ids(&claim_at(&store, "worker-2", START + 11 * MINUTE).await), [late.id]);
    }

    async fn a_claim_can_be_limited_by_tenant(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "a.example").await;
        let other = add_receiving_domain(&store, TENANT_B, "b.example").await;
        let backlog = receive_each_second(&store, &domain, 6).await;
        let theirs = receive_each_second(&store, &other, 2).await;
        let unlimited = claim_fairly(&store, "w-unlimited", 4, InboundClaimLimits::default()).await;
        assert_eq!(claimed_ids(&unlimited), backlog[..4]);
        release(&store, "w-unlimited").await;

        let two_each = InboundClaimLimits { max_per_tenant: Some(2), ..InboundClaimLimits::default() };
        let capped = claim_fairly(&store, "w-capped", 4, two_each.clone()).await;
        assert_eq!(claimed_of(&capped, TENANT_A), backlog[..2]);
        assert_eq!(claimed_of(&capped, TENANT_B), theirs);
        assert!(capped.iter().all(|action| action.message.action_attempts == 1));

        let without_b =
            InboundClaimLimits { excluded_tenants: vec![TENANT_B], ..InboundClaimLimits::default() };
        let excluded = claim_fairly(&store, "w-excluded", 10, without_b).await;
        assert_eq!(claimed_ids(&excluded), backlog[2..]);
        let untouched = store.inbound.message(TENANT_B, theirs[0]).await.expect("readable").expect("the message");
        assert_eq!(untouched.action_attempts, 1);
        let nobody = InboundClaimLimits { excluded_tenants: vec![TENANT_A, TENANT_B], ..two_each };
        assert!(claim_fairly(&store, "w-nothing", 10, nobody).await.is_empty());
    }

    async fn running_actions_count_against_the_share_of_their_tenant(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "a.example").await;
        let other = add_receiving_domain(&store, TENANT_B, "b.example").await;
        let backlog = receive_each_second(&store, &domain, 5).await;
        let theirs = receive_each_second(&store, &other, 1).await;
        for (owner, running, expected) in [
            ("w-1", vec![(TENANT_A, 2)], vec![backlog[0], theirs[0]]),
            ("w-2", vec![(TENANT_A, 3)], theirs.clone()),
            ("w-3", vec![(TENANT_A, 7), (TENANT_B, 3)], vec![]),
        ] {
            let limits = InboundClaimLimits {
                max_per_tenant: Some(3),
                slots_in_use: HashMap::from_iter(running),
                ..InboundClaimLimits::default()
            };
            assert_eq!(claimed_ids(&claim_fairly(&store, owner, 10, limits).await), expected, "{owner}");
            release(&store, owner).await;
        }
    }

    async fn a_claim_takes_the_smaller_of_its_maximum_and_the_free_share(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "a.example").await;
        let backlog = receive_each_second(&store, &domain, 6).await;
        for (owner, max, running, expected) in
            [("w-1", 2, 1, &backlog[..2]), ("w-2", 5, 3, &backlog[2..3]), ("w-3", 2, 0, &backlog[3..5])]
        {
            let limits = InboundClaimLimits {
                max_per_tenant: Some(4),
                slots_in_use: HashMap::from([(TENANT_A, running)]),
                ..InboundClaimLimits::default()
            };
            assert_eq!(claimed_ids(&claim_fairly(&store, owner, max, limits).await), expected, "{owner}");
        }
    }

    async fn gateway_mail_is_claimed_only_by_its_link(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "a.example").await;
        let link_id = ids::new_id();
        let to_link = InboundMessageDraft {
            route_id: Some(link_id),
            ..received(&store, &domain, InboundActionKind::Gateway)
        };
        let waiting = receive(&store, to_link).await;
        receive(&store, received(&store, &domain, InboundActionKind::Gateway)).await;
        let limits = InboundClaimLimits { max_per_tenant: Some(5), ..InboundClaimLimits::default() };
        assert!(claim(&store).await.is_empty() && claim_fairly(&store, OWNER, 5, limits).await.is_empty());
        let claim_link = async |now| {
            store.inbound.claim_gateway_actions(link_id, OWNER, 10, now, MINUTE).await.expect("claimed")
        };
        let claimed = only(claim_link(START).await);
        assert_eq!((claimed.message.id, claimed.raw), (waiting.id, Some(StoredBody::Inline(waiting.raw.clone()))));
        assert!(claim_link(START).await.is_empty());
        let again = only(claim_link(START + MINUTE).await);
        let delivered = InboundActionOutcome { claim_token: Some(claimed.claim_token), ..done(&store) };
        assert!(!complete(&store, waiting.id, OWNER, delivered.clone()).await);
        let delivered = InboundActionOutcome { claim_token: Some(again.claim_token), ..delivered };
        assert!(complete(&store, waiting.id, OWNER, delivered).await);
        assert!(claim_link(START + DAY).await.is_empty());
    }

    async fn held_gateway_mail_is_counted_by_link_and_claimed_when_it_is_overdue(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "a.example").await;
        let (busy, quiet) = (ids::new_id(), ids::new_id());
        let mut bytes = HashMap::new();
        let mut held = Vec::new();
        for link_id in [busy, busy, quiet] {
            let to_link = InboundMessageDraft {
                route_id: Some(link_id),
                ..received(&store, &domain, InboundActionKind::Gateway)
            };
            let message = receive(&store, to_link).await;
            *bytes.entry(link_id).or_insert(0) += message.raw.len() as i64;
            held.push(message);
            store.clock.advance(MINUTE);
        }

        let mail_of = |link_id, messages, oldest_received_at| {
            HeldGatewayMail { link_id, messages, bytes: bytes[&link_id], oldest_received_at }
        };
        let (of_busy, of_quiet) = (mail_of(busy, 2, START), mail_of(quiet, 1, START + 2 * MINUTE));
        let counted = async |link_id| store.inbound.held_gateway_mail(link_id).await.expect("readable");
        assert_eq!(sorted(counted(None).await.iter().map(|held| held.messages)), [1, 2]);
        assert_eq!(counted(Some(busy)).await, [of_busy]);
        assert_eq!(counted(Some(quiet)).await, [of_quiet]);
        let now = store.now();
        let overdue = store.inbound.claim_overdue_gateway_actions(busy, START + MINUTE, OWNER, 10, now, MINUTE).await;
        let overdue = only(overdue.expect("claimed"));
        assert_eq!(overdue.message.id, held[0].id);
        assert!(complete(&store, held[0].id, OWNER, done(&store)).await);
        assert_eq!(counted(Some(busy)).await[0].messages, 1);
    }

    async fn the_forward_backlog_counts_the_waiting_forwards_of_a_tenant(store) {
        let backlog = async |tenant_id, domain: &str| {
            store.inbound.forward_backlog(tenant_id, domain).await.expect("the backlog is readable")
        };
        assert_eq!(backlog(TENANT_A, "a.example").await, ForwardBacklog::default());
        for (tenant_id, source, sending_domain, size, recipients) in [
            (TENANT_A, MessageSource::Forward, "a.example", 1000, vec!["x@dest.example", "y@dest.example"]),
            (TENANT_A, MessageSource::Forward, "a.example", 3000, vec!["x@dest.example"]),
            (TENANT_A, MessageSource::Forward, "b.example", 500, vec!["x@dest.example"]),
            (TENANT_A, MessageSource::Api, "a.example", 7000, vec!["x@dest.example"]),
            (TENANT_B, MessageSource::Forward, "a.example", 9000, vec!["x@dest.example"]),
        ] {
            let message = AcceptedMessage {
                tenant_id,
                source,
                sending_domain: Some(sending_domain.to_owned()),
                raw: store.raw(size),
                ..store.message_to(&recipients)
            };
            store.accept(message).await;
        }

        for (tenant_id, domain, messages, bytes, of_domain) in [
            (TENANT_A, "a.example", 3, 4500, 2),
            (TENANT_A, "B.Example", 3, 4500, 1),
            (TENANT_B, "a.example", 1, 9000, 1),
            (ids::new_id(), "a.example", 0, 0, 0),
        ] {
            let expected =
                ForwardBacklog { tenant_messages: messages, tenant_bytes: bytes, domain_messages: of_domain };
            assert_eq!(backlog(tenant_id, domain).await, expected);
        }
    }

    async fn a_claim_honors_its_maximum_and_an_expired_lease_is_free(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        receive_each_second(&store, &domain, 5).await;
        let unlimited = InboundClaimLimits::default();
        for (owner, max, expected) in [(OWNER, 2, 2), ("worker-2", 10, 3), ("worker-3", 10, 0), ("worker-3", 0, 0)] {
            assert_eq!(claim_fairly(&store, owner, max, unlimited.clone()).await.len(), expected, "{owner} {max}");
        }

        assert_eq!(claim_at(&store, "worker-3", store.now() + 2 * MINUTE).await.len(), 5);
    }

    async fn only_the_owner_extends_a_lease(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        assert!(!extend(&store, id, OWNER, START + HOUR).await);
        let first = only(claim(&store).await);
        assert!(!extend(&store, id, "worker-2", START + HOUR).await);
        assert!(!extend(&store, ids::new_id(), OWNER, START + HOUR).await);
        let taken = only(claim_at(&store, "worker-2", START + 2 * MINUTE).await);
        assert_eq!(taken.message.action_attempts, 2);
        assert!(first.claim_token < taken.claim_token);
        assert!(!extend(&store, id, OWNER, START + HOUR).await);
        assert!(claim_at(&store, "worker-3", START + 179 * SECOND).await.is_empty());
        assert!(extend(&store, id, "worker-2", START + 10 * MINUTE).await);
        assert!(claim_at(&store, "worker-3", START + 5 * MINUTE).await.is_empty());
    }

    async fn a_released_lease_gives_its_attempt_back(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        assert_eq!(claim(&store).await.len(), 1);
        for (owner, released, attempts) in [("worker-2", 0, 1), (OWNER, 1, 0)] {
            assert_eq!(release(&store, owner).await, released);
            assert_eq!(existing(&store, id).await.action_attempts, attempts);
        }

        assert_eq!(only(claim(&store).await).message.action_attempts, 1);
    }

    async fn actions_are_counted_by_state(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        receive_each_second(&store, &domain, 3).await;
        receive(&store, received(&store, &domain, InboundActionKind::Store)).await;
        let claimed = claim_fairly(&store, OWNER, 1, InboundClaimLimits::default()).await;
        assert!(complete(&store, claimed[0].message.id, OWNER, failed(&store, "x")).await);
        for (state, expected) in [(InboundActionState::Pending, 2), (InboundActionState::Failed, 1)] {
            assert_eq!(store.inbound.count_actions(state).await.expect("readable"), expected);
        }
    }

    async fn a_forward_frees_its_body_and_a_webhook_keeps_it(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let hook = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        let forward = receive(&store, received(&store, &domain, InboundActionKind::Forward)).await.id;
        assert_eq!(claim(&store).await.len(), 2);
        store.clock.advance(5 * SECOND);
        let outbound_id = ids::new_id();
        let ignored_error = InboundActionOutcome { error: Some("ignored".to_owned()), ..done(&store) };
        let forwarded =
            InboundActionOutcome { forward_message_id: Some(outbound_id), free_body: true, ..done(&store) };
        assert!(complete(&store, hook, OWNER, ignored_error).await);
        assert!(complete(&store, forward, OWNER, forwarded).await);
        for (id, has_raw, forward_message_id) in [(hook, true, None), (forward, false, Some(outbound_id))] {
            let message = existing(&store, id).await;
            assert_eq!((message.action_state, message.action_attempts), (InboundActionState::Done, 1));
            assert_eq!((message.action_next_attempt_at, message.action_last_error), (None, None));
            assert_eq!(message.action_finished_at, Some(store.now()));
            assert_eq!((message.has_raw, message.forward_message_id), (has_raw, forward_message_id));
            assert_eq!(body(&store, TENANT_A, id).await.is_some(), has_raw);
        }

        assert!(claim_at(&store, "worker-2", START + DAY).await.is_empty());
    }

    async fn a_retry_waits_and_a_failure_is_final(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        assert_eq!(claim(&store).await.len(), 1);
        let next = START + 5 * MINUTE;
        let unavailable = InboundActionOutcome {
            error: Some("HTTP 503\r\nfrom receiver".to_owned()),
            ..outcome(&store, InboundActionProgress::RetryAt(next))
        };
        assert!(complete(&store, id, OWNER, unavailable).await);
        let waiting = existing(&store, id).await;
        assert_eq!((waiting.action_state, waiting.action_attempts), (InboundActionState::Pending, 1));
        assert_eq!((waiting.action_next_attempt_at, waiting.action_finished_at), (Some(next), None));
        assert_eq!(waiting.action_last_error.as_deref(), Some("HTTP 503  from receiver"));
        assert!(claim_at(&store, "worker-2", next - SECOND).await.is_empty());
        assert_eq!(claim_at(&store, "worker-2", next).await.len(), 1);
        store.clock.advance(6 * MINUTE);
        assert!(complete(&store, id, "worker-2", failed(&store, &"x".repeat(5000))).await);
        let ended = existing(&store, id).await;
        assert_eq!((ended.action_state, ended.action_attempts), (InboundActionState::Failed, 2));
        assert_eq!((ended.action_next_attempt_at, ended.action_finished_at), (None, Some(store.now())));
        assert_eq!(ended.action_last_error, Some("x".repeat(1000)));
        assert!(ended.has_raw);
    }

    async fn only_the_lease_holder_completes_an_action(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        assert!(!complete(&store, id, OWNER, done(&store)).await);
        assert_eq!(claim(&store).await.len(), 1);
        store.clock.advance(10 * MINUTE);
        for (id, owner, expected) in
            [(id, "worker-2", false), (ids::new_id(), OWNER, false), (id, OWNER, true), (id, OWNER, false)]
        {
            assert_eq!(complete(&store, id, owner, done(&store)).await, expected, "{owner}");
        }
    }

    async fn a_crashing_runner_uses_up_the_attempts(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        for attempt in 1..=3_u32 {
            let claimed = only(claim_at(&store, &format!("runner-{attempt}"), START + 2 * attempt * MINUTE).await);
            assert_eq!(claimed.message.action_attempts, i64::from(attempt));
        }

        assert!(complete(&store, id, "runner-3", failed(&store, "attempts used up")).await);
        assert_eq!(existing(&store, id).await.action_attempts, 3);
        assert_eq!(retry(&store, id).await, InboundRetryResult::Queued);
        assert_eq!(existing(&store, id).await.action_attempts, 0);
    }

    async fn the_outcome_of_an_earlier_claim_is_refused(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        let done_by = async |claimed: &ClaimedInboundAction, owner: &str| {
            let outcome = InboundActionOutcome { claim_token: Some(claimed.claim_token), ..done(&store) };
            complete(&store, id, owner, outcome).await
        };
        let expired = only(claim(&store).await);
        let released = only(claim_at(&store, OWNER, START + 5 * MINUTE).await);
        assert_eq!(release(&store, OWNER).await, 1);
        let current = only(claim(&store).await);
        assert_eq!(released.message.action_attempts, current.message.action_attempts);
        for (claimed, owner, expected) in [
            (&expired, OWNER, false),
            (&released, OWNER, false),
            (&current, "worker-2", false),
            (&current, OWNER, true),
        ] {
            assert_eq!(done_by(claimed, owner).await, expected);
        }

        assert_eq!(retry(&store, id).await, InboundRetryResult::Queued);
        let retried = only(claim(&store).await);
        assert_eq!(retried.message.action_attempts, 1);
        assert!(expired.claim_token < released.claim_token && released.claim_token < current.claim_token);
        assert!(!done_by(&current, OWNER).await && done_by(&retried, OWNER).await);
    }

    async fn a_finished_action_with_a_body_can_be_retried(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let mut message_ids = Vec::new();
        for kind in [
            InboundActionKind::Webhook,
            InboundActionKind::Webhook,
            InboundActionKind::Forward,
            InboundActionKind::Store,
            InboundActionKind::Discard,
        ] {
            message_ids.push(receive(&store, received(&store, &domain, kind)).await.id);
        }

        assert_eq!(claim(&store).await.len(), 3);
        let forwarded = InboundActionOutcome { free_body: true, ..done(&store) };
        for (id, outcome) in message_ids.iter().zip([failed(&store, "gone"), done(&store), forwarded]) {
            assert!(complete(&store, *id, OWNER, outcome).await);
        }

        store.clock.advance(HOUR);
        for (id, expected) in [
            (message_ids[0], InboundRetryResult::Queued),
            (message_ids[0], InboundRetryResult::AlreadyPending),
            (message_ids[1], InboundRetryResult::Queued),
            (message_ids[2], InboundRetryResult::NotRetryable),
            (message_ids[3], InboundRetryResult::NotRetryable),
            (message_ids[4], InboundRetryResult::NotRetryable),
            (ids::new_id(), InboundRetryResult::NotFound),
        ] {
            assert_eq!(retry(&store, id).await, expected);
        }

        let again = existing(&store, message_ids[0]).await;
        assert_eq!((again.action_state, again.action_attempts), (InboundActionState::Pending, 0));
        assert_eq!((again.action_next_attempt_at, again.action_finished_at), (Some(store.now()), None));
        assert_eq!(claim(&store).await.len(), 2);
    }

    async fn every_retry_is_a_new_generation_and_keeps_a_running_lease(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let to_postmaster = InboundMessageDraft {
            route_id: None,
            auth: InboundAuthResults { spf_helo: InboundVerdict::SoftFail, ..passed() },
            ..received(&store, &domain, InboundActionKind::Webhook)
        };
        let draft = receive(&store, to_postmaster).await;
        let first = existing(&store, draft.id).await;
        assert_eq!((first.auth, first.route_id, first.retry_generation), (draft.auth, None, 0));
        for generation in 1..=3 {
            assert_eq!(claim(&store).await.len(), 1);
            assert_eq!(retry(&store, draft.id).await, InboundRetryResult::AlreadyPending);
            assert!(extend(&store, draft.id, OWNER, store.now() + 5 * MINUTE).await);
            assert!(complete(&store, draft.id, OWNER, failed(&store, "x")).await);
            assert_eq!(retry(&store, draft.id).await, InboundRetryResult::Queued);
            assert_eq!(existing(&store, draft.id).await.retry_generation, generation);
        }
    }

    async fn only_a_finished_action_carries_a_note(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Forward)).await.id;
        let noted = |note: &str, outcome| InboundActionOutcome { note: Some(note.to_owned()), ..outcome };
        assert_eq!(claim(&store).await.len(), 1);
        assert!(complete(&store, id, OWNER, noted("all targets_suppressed!", done(&store))).await);
        assert_eq!(existing(&store, id).await.action_note.as_deref(), Some("alltargets_suppressed"));
        assert_eq!(retry(&store, id).await, InboundRetryResult::Queued);
        assert_eq!(existing(&store, id).await.action_note, None);
        assert_eq!(claim(&store).await.len(), 1);
        assert!(complete(&store, id, OWNER, noted("ignored", failed(&store, "gave up"))).await);
        assert_eq!(existing(&store, id).await.action_note, None);
    }

    async fn a_deleted_message_takes_its_body_along(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let id = receive(&store, received(&store, &domain, InboundActionKind::Webhook)).await.id;
        assert_eq!(claim(&store).await.len(), 1);
        for expected in [true, false] {
            assert_eq!(store.inbound.delete(TENANT_A, id).await.expect("answered"), expected);
        }

        assert_eq!((stored(&store, id).await, body(&store, TENANT_A, id).await), (None, None));
        assert!(!complete(&store, id, OWNER, done(&store)).await);
        assert!(claim_at(&store, "worker-2", START + DAY).await.is_empty());
    }

    async fn usage_counts_messages_bodies_and_actions(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let second_domain = add_receiving_domain(&store, TENANT_A, "example.net").await;
        let other = add_receiving_domain(&store, TENANT_B, "other.test").await;
        assert_eq!(usage(&store, None, None).await, InboundUsage::default());
        let sized = |domain, kind, received_at, size| InboundMessageDraft {
            raw: store.raw(size),
            ..inbound(&store, domain, kind, received_at)
        };
        let oldest = START - 3 * HOUR;
        let newer = START - HOUR;
        for draft in [
            sized(&domain, InboundActionKind::Webhook, oldest, 1000),
            sized(&domain, InboundActionKind::Webhook, newer, 2000),
            sized(&domain, InboundActionKind::Store, START, 3000),
            sized(&domain, InboundActionKind::Discard, START, 4000),
            sized(&second_domain, InboundActionKind::Store, START, 500),
            sized(&other, InboundActionKind::Store, START, 700),
        ] {
            receive(&store, draft).await;
        }

        let claimed = claim(&store).await;
        assert!(complete(&store, claimed[0].message.id, OWNER, failed(&store, "x")).await);
        let expect = |messages, body_bytes, unsettled, oldest_pending_at| InboundUsage {
            messages,
            body_bytes,
            pending: unsettled,
            failed: unsettled,
            oldest_pending_at,
        };
        for (tenant_id, domain_id, expected) in [
            (None, None, expect(6, 7200, 1, Some(newer))),
            (Some(TENANT_A), None, expect(5, 6500, 1, Some(newer))),
            (Some(TENANT_A), Some(domain.id), expect(4, 6000, 1, Some(newer))),
            (Some(TENANT_B), None, expect(1, 700, 0, None)),
            (Some(TENANT_B), Some(domain.id), InboundUsage::default()),
        ] {
            assert_eq!(usage(&store, tenant_id, domain_id).await, expected);
        }

        let of = |domain: &Domain, bytes| (domain.tenant_id, Some(domain.id), bytes);
        let of_a = [of(&domain, 6000), of(&second_domain, 500)];
        for (tenant_ids, expected) in [
            (None, [&of_a[..], &[of(&other, 700)]].concat()),
            (Some([TENANT_A]), of_a.to_vec()),
            (Some([TENANT_B]), vec![of(&other, 700)]),
        ] {
            let stored = store.inbound.stored_bytes(tenant_ids.as_ref().map(<[Uuid; 1]>::as_slice)).await;
            let stored = stored.expect("the usage is readable").into_iter();
            assert_eq!(sorted(stored.map(|one| (one.tenant_id, one.domain_id, one.bytes))), sorted(expected));
        }
    }

    async fn an_erasure_needs_a_filter_and_stays_with_its_tenant(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let second_domain = add_receiving_domain(&store, TENANT_A, "example.net").await;
        let other = add_receiving_domain(&store, TENANT_B, "other.test").await;
        let from = |domain, kind, sender: &str| InboundMessageDraft {
            envelope_from: sender.to_owned(),
            ..received(&store, domain, kind)
        };
        let mut victims = Vec::new();
        for kind in [InboundActionKind::Webhook, InboundActionKind::Store, InboundActionKind::Webhook] {
            victims.push(receive(&store, from(&domain, kind, "Victim@Sender.Test")).await.id);
        }

        let bystander = receive(&store, from(&domain, InboundActionKind::Store, "friend@sender.test")).await.id;
        receive(&store, from(&second_domain, InboundActionKind::Store, "friend@sender.test")).await;
        let theirs = receive(&store, from(&other, InboundActionKind::Store, "victim@sender.test")).await.id;
        let paging_only = InboundMessageQuery { limit: 5, cursor: Some("x".to_owned()), ..of_tenant_a() };
        for query in [of_tenant_a(), paging_only] {
            let error = store.inbound.delete_matching(&query).await.expect_err("a filter is needed");
            assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
        }

        let of_victim = InboundMessageQuery { sender: Some("victim@sender.test".to_owned()), ..of_tenant_a() };
        assert_eq!(erase(&store, of_victim).await, 3);
        for victim in victims {
            assert_eq!((stored(&store, victim).await, body(&store, TENANT_A, victim).await), (None, None));
        }

        let of_second = InboundMessageQuery { domain_id: Some(second_domain.id), ..of_tenant_a() };
        assert_eq!((erase(&store, of_second.clone()).await, erase(&store, of_second).await), (1, 0));
        assert_eq!(found(&store, of_tenant_a()).await, [bystander]);
        assert!(body(&store, TENANT_B, theirs).await.is_some());
    }

    async fn retention_follows_the_server_and_the_domain(store) {
        let store = with_retention(store, 7, 0).await;
        let plain = add_receiving_domain(&store, TENANT_A, "default.example").await;
        let short = add_receiving_domain(&store, TENANT_A, "short.example").await;
        let forever = add_receiving_domain(&store, TENANT_A, "forever.example").await;
        let long = add_receiving_domain(&store, TENANT_A, "long.example").await;
        for (domain, days) in [(&short, 2), (&forever, 0), (&long, 30)] {
            keep_for(&store, domain, days).await;
        }

        let aged = async |domain: &Domain, days: u32, kind| {
            receive(&store, inbound(&store, domain, kind, START - days * DAY)).await.id
        };
        let long_kept = aged(&long, 20, InboundActionKind::Store).await;
        let pending = aged(&plain, 40, InboundActionKind::Webhook).await;
        let mut kept = vec![long_kept, pending];
        for (domain, days, is_kept) in
            [(&plain, 8, false), (&plain, 6, true), (&short, 3, false), (&short, 1, true), (&forever, 400, true)]
        {
            let id = aged(domain, days, InboundActionKind::Store).await;
            kept.extend(is_kept.then_some(id));
        }

        aged(&long, 31, InboundActionKind::Store).await;
        aged(&plain, 9, InboundActionKind::Discard).await;
        assert_eq!(expire(&store).await, 4);
        assert_eq!(sorted(found(&store, of_tenant_a()).await), sorted(kept.clone()));

        keep_for(&store, &long, 10).await;
        assert_eq!(claim(&store).await.len(), 1);
        assert!(complete(&store, pending, OWNER, failed(&store, "gave up")).await);
        assert_eq!(expire(&store).await, 2);
        assert_eq!(sorted(found(&store, of_tenant_a()).await), sorted(kept[2..].to_vec()));
    }

    async fn mail_is_kept_without_a_server_limit(store) {
        let store = with_retention(store, 0, 0).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        receive(&store, inbound(&store, &domain, InboundActionKind::Store, START - 1000 * DAY)).await;
        assert_eq!((expire(&store).await, expire(&store).await), (0, 0));
        assert_eq!(found(&store, of_tenant_a()).await.len(), 1);
        let health = store.maintenance.health().await.expect("the health is readable");
        let expected = "retention_unlimited:Inbound:RetentionDays";
        assert!(health.warnings.iter().any(|warning| warning == expected), "{:?}", health.warnings);
    }

    async fn the_ceiling_cuts_what_a_domain_chose(store) {
        let store = with_retention(store, 7, 10).await;
        let long = add_receiving_domain(&store, TENANT_A, "long.example").await;
        let forever = add_receiving_domain(&store, TENANT_A, "forever.example").await;
        let plain = add_receiving_domain(&store, TENANT_A, "plain.example").await;
        keep_for(&store, &long, 90).await;
        keep_for(&store, &forever, 0).await;
        let mut kept = Vec::new();
        for (domain, days, is_kept) in
            [(&long, 11, false), (&long, 9, true), (&forever, 400, false), (&plain, 8, false), (&plain, 6, true)]
        {
            let draft = inbound(&store, domain, InboundActionKind::Store, START - days * DAY);
            let id = receive(&store, draft).await.id;
            kept.extend(is_kept.then_some(id));
        }

        assert_eq!(expire(&store).await, 3);
        assert_eq!(sorted(found(&store, of_tenant_a()).await), sorted(kept));
    }

    async fn a_retried_message_survives_retention(store) {
        let store = with_retention(store, 7, 0).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let old = inbound(&store, &domain, InboundActionKind::Webhook, START - 30 * DAY);
        let id = receive(&store, old).await.id;
        assert_eq!(claim(&store).await.len(), 1);
        assert!(complete(&store, id, OWNER, failed(&store, "x")).await);
        assert_eq!(retry(&store, id).await, InboundRetryResult::Queued);
        assert_eq!(expire(&store).await, 0);
        assert!(stored(&store, id).await.is_some() && body(&store, TENANT_A, id).await.is_some());
    }

    async fn retention_and_erasure_work_through_many_batches(store) {
        let store = with_retention(store, 7, 0).await;
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let old = START - 20 * DAY;
        let drafts = (0..520_u64).map(|index| InboundMessageDraft {
            envelope_from: if index % 2 == 0 { "even@sender.test" } else { "odd@sender.test" }.to_owned(),
            raw: store.raw(64),
            ..inbound(&store, &domain, InboundActionKind::Store, old + Duration::from_millis(index))
        });
        store.inbound.accept(drafts.collect()).await.expect("the messages are accepted");
        let fresh = receive(&store, received(&store, &domain, InboundActionKind::Store)).await.id;
        let odd = InboundMessageQuery { sender: Some("odd@sender.test".to_owned()), ..of_tenant_a() };
        assert_eq!(erase(&store, odd).await, 260);
        assert_eq!(expire(&store).await, 260);
        assert_eq!(found(&store, of_tenant_a()).await, [fresh]);
        assert_eq!(usage(&store, None, None).await.body_bytes, 1500);
    }

    async fn received_mail_is_kept_to_the_day_over_many_days(store) {
        let store = with_retention(store, 7, 10).await;
        let mut domains = Vec::new();
        for (name, own_days, expected_days) in [
            ("default.example", None, 7),
            ("short.example", Some(2), 2),
            ("forever.example", Some(0), 10),
            ("long.example", Some(30), 10),
        ] {
            let domain = add_receiving_domain(&store, TENANT_A, name).await;
            if let Some(days) = own_days {
                keep_for(&store, &domain, days).await;
            }

            domains.push((domain, expected_days));
        }

        let protected = inbound(&store, &domains[0].0, InboundActionKind::Webhook, START - MINUTE);
        let protected = receive(&store, protected).await.id;
        let mut removed = 0;
        for day in 0..15_i64 {
            let received_at = store.now() - MINUTE;
            let stored = |domain| inbound(&store, domain, InboundActionKind::Store, received_at);
            let drafts = domains.iter().map(|(domain, _)| stored(domain));
            store.inbound.accept(drafts.collect()).await.expect("the messages are accepted");
            removed += expire(&store).await;
            for (domain, days) in &domains {
                let is_default = domain.id == domains[0].0.id;
                let expected = (day + 1).min(*days) + i64::from(is_default);
                let messages = usage(&store, Some(TENANT_A), Some(domain.id)).await.messages;
                assert_eq!(messages, expected, "{} on day {day}", domain.name);
            }

            store.clock.advance(DAY);
        }

        assert!(removed > 0 && stored(&store, protected).await.is_some());
    }

    async fn parallel_workers_never_claim_the_same_action(store) {
        let domain = add_receiving_domain(&store, TENANT_A, "example.com").await;
        let drafts: Vec<_> = (0..60_u32)
            .map(|number| inbound(&store, &domain, InboundActionKind::Webhook, START - number * SECOND))
            .collect();
        let expected = sorted(drafts.iter().map(|draft| draft.id));
        store.inbound.accept(drafts).await.expect("the messages are accepted");
        let claimed = together(["w-1", "w-2", "w-3", "w-4"].into_iter().map(|owner| claim_all(&store, owner))).await;
        assert_eq!(sorted(claimed.into_iter().flatten()), expected);
    }
}
