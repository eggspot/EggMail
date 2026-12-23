use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{LogLevel, ids};
use eggmail_dkim::dns_record;
use eggmail_dns::RecordType;
use eggmail_policy::{VerificationOptions, VerificationSchedule};
use eggmail_server::change_signal::ChangeSignal;
use eggmail_server::domains::checker::{DomainChecker, RecordStatus};
use eggmail_server::domains::records::{RecordOptions, RecordPurpose, RecordValue};
use eggmail_server::domains::registration::{DomainRegistrar, RegisteredDomain};
use eggmail_server::domains::registration_at_start::{
    LEASE_NAME, RegistrationReport, SkippedDomain, register_listed_domains,
};
use eggmail_server::domains::verification::{DomainVerification, LOCK};
use eggmail_server::domains::{dkim_keys, zone_file};
use eggmail_server::platform_events::PlatformEvents;
use eggmail_storage::records::{DkimKey, Domain, DomainStatus, InboundDomainSettings, Tenant};
use eggmail_testkit::{PlainSecrets, StaticDns};
use uuid::Uuid;

use crate::domain_records::{BOUNCE_DOMAIN, DOMAIN, SENDING_ADDRESS, options_of_server, record_of};
use crate::stores::{DAY, MINUTE, START, TestStore, only, together};

const MAX_DOMAINS: usize = 200;
const PAST_THE_FIRST_CHECK: Duration = Duration::from_secs(91);

pub(crate) fn registrar(store: &TestStore) -> DomainRegistrar {
    let options = RecordOptions {
        sending_address: Some(SENDING_ADDRESS.parse().expect("an address")),
        ..options_of_server()
    };
    DomainRegistrar {
        config: store.config.clone(),
        secrets: Arc::new(PlainSecrets),
        clock: Arc::clone(&store.clock) as _,
        options: Arc::new(options),
        schedule: VerificationSchedule::new(VerificationOptions::default()).expect("the default schedule is valid"),
        changes: Arc::new(ChangeSignal::default()),
    }
}

async fn register_with_limit(store: &TestStore, names: &[&str], max_domains: usize) -> RegistrationReport {
    let names: Vec<_> = names.iter().map(|name| (*name).to_owned()).collect();
    let report = register_listed_domains(&names, max_domains, &registrar(store), &*store.log).await;
    report.expect("the domains are registered")
}

async fn register(store: &TestStore, names: &[&str]) -> RegistrationReport {
    register_with_limit(store, names, MAX_DOMAINS).await
}

async fn tenants(store: &TestStore) -> Vec<Tenant> {
    store.config.tenants().await.expect("the tenants are readable")
}

async fn domains(store: &TestStore) -> Vec<Domain> {
    store.config.domains(None).await.expect("the domains are readable")
}

async fn domain(store: &TestStore, name: &str) -> Domain {
    let found = store.config.find_domain(name).await.expect("the domains are readable");
    found.unwrap_or_else(|| panic!("{name} is registered"))
}

async fn keys(store: &TestStore, domain_id: Uuid) -> Vec<DkimKey> {
    store.config.dkim_keys(domain_id).await.expect("the keys are readable")
}

fn skipped(name: &str, reason: &str) -> SkippedDomain {
    SkippedDomain { name: name.to_owned(), reason: reason.to_owned() }
}

on_both_stores! {
    async fn a_first_start_makes_the_default_tenant_and_logs_the_records_to_create(store) {
        let report = register(&store, &["Example.COM", "mail.example.org."]).await;
        let expected = ["example.com".to_owned(), "mail.example.org".to_owned()];
        assert_eq!(report, RegistrationReport { registered: expected.to_vec(), ..RegistrationReport::default() });
        let tenant = only(tenants(&store).await);
        assert_eq!((tenant.name.as_str(), tenant.slug.as_str(), tenant.enabled), ("Default", "default", true));
        for name in &expected {
            let domain = domain(&store, name).await;
            assert_eq!((domain.tenant_id, domain.status), (tenant.id, DomainStatus::Pending));
            assert_eq!(domain.return_path_host, Some(format!("bounce.{name}")));
            assert!(domain.next_check_at.is_some());
            assert!(only(keys(&store, domain.id).await).active);
        }

        let lines = store.logged();
        let log = lines.join("\n");
        let parts = [
            "Information domains: Registered example.com for tenant 'Default'.",
            "DNS records to create for example.com",
            "._domainkey.example.com. 3600 IN TXT \"v=DKIM1; k=rsa; p=",
            "example.com. 3600 IN TXT \"v=spf1 ip4:192.0.2.10 ~all\"",
            "_dmarc.example.com. 3600 IN TXT \"v=DMARC1; p=none; rua=mailto:dmarc@example.com\"",
            "bounce.example.com. 3600 IN CNAME bounces.mail.test.",
            "; MX bounces.mail.test -> 10 mta.mail.test (published once by whoever runs EggMail, not in this zone)",
            "DNS records to create for mail.example.org",
        ];
        for part in parts {
            assert!(log.contains(part), "{part} is not in {log}");
        }

        assert!(lines.iter().all(|line| !line.contains('\n')));
        assert!(!log.contains("_smtp._tls"));
        assert!(!log.to_uppercase().contains("PRIVATE"));
    }

    async fn a_later_start_registers_only_what_is_new(store) {
        register(&store, &[DOMAIN]).await;
        let logged = store.logged().len();
        let domain_id = domain(&store, DOMAIN).await.id;
        let key_id = only(keys(&store, domain_id).await).id;

        let again = register(&store, &[DOMAIN, "EXAMPLE.com"]).await;
        assert_eq!(again.already_registered, [DOMAIN]);
        assert!(again.registered.is_empty());
        assert_eq!(store.logged().len(), logged);
        assert_eq!((tenants(&store).await.len(), domains(&store).await.len()), (1, 1));
        assert_eq!(only(keys(&store, domain_id).await).id, key_id);

        let more = register(&store, &[DOMAIN, "second.example.com"]).await;
        assert_eq!(more.registered, ["second.example.com"]);
        let new_lines = store.logged().split_off(logged).join("\n");
        assert!(new_lines.contains("DNS records to create for second.example.com"));
        assert!(!new_lines.contains("DNS records to create for example.com"));
    }

    async fn the_oldest_active_tenant_gets_the_domains(store) {
        store.add_tenant("Globex", START - 2 * DAY, true).await;
        let older = store.add_tenant("Acme", START - 30 * DAY, true).await;
        store.add_tenant("Closed", START - 90 * DAY, false).await;
        register(&store, &[DOMAIN]).await;
        assert_eq!(tenants(&store).await.len(), 3);
        assert_eq!(domain(&store, DOMAIN).await.tenant_id, older.id);
        assert!(store.logged().join("\n").contains("for tenant 'Acme'"));
    }

    async fn a_domain_of_another_tenant_is_left_alone(store) {
        store.add_tenant("Acme", START - 30 * DAY, true).await;
        let other = store.add_tenant("Globex", START - 2 * DAY, true).await;
        let taken = "taken.example.com";
        registrar(&store).register(other.id, taken).await.expect("the domain is registered");
        let report = register(&store, &[taken, "free.example.com"]).await;
        assert_eq!(report.registered, ["free.example.com"]);
        assert_eq!(report.skipped, [skipped(taken, "registered by another tenant")]);
        assert_eq!(domain(&store, taken).await.tenant_id, other.id);
        assert!(store.log.at(LogLevel::Warning).iter().any(|entry| entry.message.contains(taken)));
    }

    async fn the_domain_limit_and_invalid_names_are_reported_and_not_fatal(store) {
        let report = register_with_limit(&store, &["a.example.com", "b.example.com", "not a domain"], 1).await;
        assert_eq!(report.registered, ["a.example.com"]);
        let expected = [
            skipped("b.example.com", "tenant domain limit reached"),
            skipped("not a domain", "not a valid domain name"),
        ];
        assert_eq!(report.skipped, expected);
    }

    async fn an_empty_list_touches_nothing(store) {
        assert_eq!(register(&store, &[]).await, RegistrationReport::default());
        assert!(tenants(&store).await.is_empty());
        assert!(store.log.entries().iter().all(|entry| entry.source != "domains"));
    }

    async fn replicas_that_start_together_register_each_domain_once(store) {
        let names = ["d1.example.com", "d2.example.com", "d3.example.com", "d4.example.com"];
        let reports = together((0..8).map(|_| register(&store, &names))).await;
        let mut registered: Vec<_> = reports.iter().flat_map(|report| report.registered.clone()).collect();
        registered.sort();
        assert_eq!(registered, names);
        assert!(reports.iter().all(|report| report.skipped.is_empty()));
        assert_eq!((tenants(&store).await.len(), domains(&store).await.len()), (1, names.len()));
        for domain in domains(&store).await {
            only(keys(&store, domain.id).await);
        }
    }

    async fn a_lease_held_by_another_replica_leaves_the_domains_to_it(store) {
        let lease = store.config.acquire_lease(LEASE_NAME, "another-replica", 2 * MINUTE, store.now()).await;
        assert!(lease.expect("the lease is taken").is_some());
        let report = register(&store, &[DOMAIN]).await;
        let left = RegistrationReport { is_left_to_another_replica: true, ..RegistrationReport::default() };
        assert_eq!(report, left);
        assert!(domains(&store).await.is_empty() && tenants(&store).await.is_empty());

        store.clock.advance(3 * MINUTE);
        assert_eq!(register(&store, &[DOMAIN]).await.registered, [DOMAIN]);
        assert!(store.lease_is_free(LEASE_NAME).await);
    }

    async fn a_default_tenant_is_made_when_every_other_is_suspended(store) {
        store.add_tenant("Suspended", START - 30 * DAY, false).await;
        assert_eq!(register(&store, &[DOMAIN]).await.registered, [DOMAIN]);
        let owner = domain(&store, DOMAIN).await.tenant_id;
        let owner = tenants(&store).await.into_iter().find(|tenant| tenant.id == owner).expect("the tenant exists");
        assert_eq!((owner.name.as_str(), owner.enabled), ("Default", true));
    }

    async fn a_suspended_default_tenant_is_explained_and_not_fatal(store) {
        store.add_tenant("Default", START - 30 * DAY, false).await;
        let report = register(&store, &[DOMAIN, "second.example.com"]).await;
        assert!(report.registered.is_empty());
        assert_eq!(report.skipped.len(), 2);
        assert!(report.skipped.iter().all(|skipped| skipped.reason.contains("every tenant is suspended")));
        assert!(store.log.at(LogLevel::Error).iter().any(|entry| entry.message.contains("activate a tenant")));
        assert!(domains(&store).await.is_empty());
        assert!(store.lease_is_free(LEASE_NAME).await);
    }

    async fn a_name_that_is_taken_leaves_no_key_behind(store) {
        let tenant = store.add_tenant("Acme", START, true).await;
        let registrar = registrar(&store);
        let first = registrar.register(tenant.id, DOMAIN).await.expect("the domain is registered");
        let version = registrar.changes.version();
        let error = registrar.register(tenant.id, DOMAIN).await.expect_err("the name is taken");
        assert!(error.is_conflict(), "{error}");
        assert_ne!(registrar.changes.version(), version);
        assert_eq!(only(domains(&store).await).id, first.domain.id);
        assert_eq!(only(keys(&store, first.domain.id).await).id, first.key.id);
    }
}

struct Verified {
    dns: Arc<StaticDns>,
    verification: DomainVerification,
    created: RegisteredDomain,
}

impl Verified {
    async fn of(store: &TestStore) -> Self {
        let tenant = store.add_tenant("Acme", START, true).await;
        let created = registrar(store).register(tenant.id, DOMAIN).await.expect("the domain is registered");
        let dns = Arc::new(StaticDns::default());
        let verification = verification(store, &dns);
        store.clock.advance(PAST_THE_FIRST_CHECK);
        Self { dns, verification, created }
    }

    async fn publish_required(&self, store: &TestStore) {
        let keys = keys(store, self.created.domain.id).await;
        let plan = self.verification.plan(&self.created.domain, &keys).await.expect("the records are planned");
        for record in plan.iter().filter(|record| record.is_required) {
            match &record.value {
                RecordValue::Txt(text) => self.dns.txt(&record.host, text),
                _ => self.dns.cname(&record.host, BOUNCE_DOMAIN),
            };
        }
    }

    async fn check(&self) -> Domain {
        let domain = self.verification.check(self.created.domain.id).await.expect("the check runs");
        domain.expect("the domain still exists")
    }

    async fn status_of(&self, purpose: RecordPurpose, store: &TestStore) -> RecordStatus {
        let domain_id = self.created.domain.id;
        let plan = self.verification.plan(&self.created.domain, &keys(store, domain_id).await).await;
        let key = record_of(&plan.expect("the records are planned"), purpose).key();
        let last = self.verification.last_check(domain_id).await.expect("the findings are readable");
        last.expect("a check was made").findings[&key].status
    }
}

pub(crate) fn verification(store: &TestStore, dns: &Arc<StaticDns>) -> DomainVerification {
    let checker = DomainChecker::new(Arc::clone(dns) as _, Arc::clone(&store.clock) as _);
    let (clock, log) = (Arc::clone(&store.clock) as _, Arc::clone(&store.log));
    let platform = PlatformEvents::new(&store.storage, clock, log.clone() as _, true);
    DomainVerification::new(registrar(store), checker, platform, log as _)
}

on_both_stores! {
    async fn a_due_domain_is_verified_once_its_records_are_published(store) {
        let rig = Verified::of(&store).await;
        assert!(rig.verification.last_check(rig.created.domain.id).await.expect("readable").is_none());
        assert_eq!(rig.verification.check_due_domains().await.expect("the pass runs"), 1);
        let unverified = domain(&store, DOMAIN).await;
        assert_eq!(unverified.status, DomainStatus::Verifying);
        assert!(unverified.last_error.is_some_and(|error| error.starts_with("DKIM record ")));
        assert_eq!(rig.verification.check_due_domains().await.expect("the pass runs"), 0);

        rig.publish_required(&store).await;
        store.clock.advance(2 * MINUTE);
        assert_eq!(rig.verification.check_due_domains().await.expect("the pass runs"), 1);
        let verified = domain(&store, DOMAIN).await;
        assert_eq!((verified.status, verified.last_error), (DomainStatus::Verified, None));
        assert!(verified.return_path_verified);
        assert_eq!(rig.status_of(RecordPurpose::Dkim, &store).await, RecordStatus::Correct);
        assert_eq!(rig.status_of(RecordPurpose::Dmarc, &store).await, RecordStatus::Missing);
        assert!(store.logged().contains(&"Information domains: Domain example.com is now verified (was verifying)."
            .to_owned()));
        let told = store.webhooks.claim("test", 10, store.now(), MINUTE).await.expect("the outbox is readable");
        assert_eq!(told.len(), 2);
        assert!(told.iter().all(|event| event.event_type == "domain.status.changed"), "{told:?}");
    }

    async fn a_dns_outage_keeps_what_the_last_check_found(store) {
        let rig = Verified::of(&store).await;
        rig.publish_required(&store).await;
        let before = rig.check().await;
        assert_eq!(before.status, DomainStatus::Verified);

        let keys = keys(&store, before.id).await;
        let host = dkim_keys::record_name(&before, &keys[0]);
        rig.dns.fail(&host, RecordType::TXT);
        store.clock.advance(DAY);
        let after = rig.check().await;
        assert_eq!((after.status, after.return_path_verified), (DomainStatus::Verified, true));
        assert_eq!(rig.status_of(RecordPurpose::Dkim, &store).await, RecordStatus::Correct);
    }

    async fn a_new_key_signs_once_it_is_published_and_the_old_one_stays_for_a_week(store) {
        let rig = Verified::of(&store).await;
        rig.publish_required(&store).await;
        rig.check().await;
        let domain = rig.created.domain.clone();
        let existing = keys(&store, domain.id).await;
        let selector = dkim_keys::next_selector(&existing, store.now());
        assert_ne!(selector, existing[0].selector);
        let next = dkim_keys::create(domain.id, selector, Arc::new(PlainSecrets), store.now(), false).await;
        let next = next.expect("a key is created");
        store.config.add_dkim_key(&next).await.expect("the key is saved");

        let active = async || {
            let keys = keys(&store, domain.id).await;
            only(keys.into_iter().filter(|key| key.active).map(|key| key.id).collect::<Vec<_>>())
        };
        rig.check().await;
        assert_eq!(active().await, rig.created.key.id);

        let host = dkim_keys::record_name(&domain, &next);
        rig.dns.txt(&host, &dns_record::value(&next.public_key_base64));
        let changes = rig.verification.registrar().changes.version();
        rig.check().await;
        assert_eq!(active().await, next.id);
        assert_ne!(rig.verification.registrar().changes.version(), changes);

        let published = async |at| {
            let keys = keys(&store, domain.id).await;
            dkim_keys::published(&keys, at).len()
        };
        assert_eq!(published(store.now() + 7 * DAY - MINUTE).await, 2);
        assert_eq!(published(store.now() + 7 * DAY).await, 1);
    }

    async fn only_one_check_of_a_domain_runs_at_a_time(store) {
        let rig = Verified::of(&store).await;
        let domain_id = rig.created.domain.id;
        let other_replica = verification(&store, &rig.dns);
        let lock = rig.verification.try_lock(domain_id).await.expect("the lease is readable").expect("it is free");
        assert!(rig.verification.try_lock(domain_id).await.expect("readable").is_none());
        assert!(other_replica.try_lock(domain_id).await.expect("readable").is_none());
        assert_eq!(rig.verification.check_due_domains().await.expect("the pass runs"), 0);
        assert_eq!(other_replica.check_due_domains().await.expect("the pass runs"), 0);

        lock.release().await;
        let abandoned = other_replica.try_lock(domain_id).await.expect("readable").expect("it is free again");
        drop(abandoned);
        assert!(rig.verification.try_lock(domain_id).await.expect("readable").is_none());
        store.clock.advance(LOCK + MINUTE);
        assert_eq!(rig.verification.check_due_domains().await.expect("the pass runs"), 1);
    }

    async fn a_domain_deleted_during_its_check_stays_deleted(store) {
        let rig = Verified::of(&store).await;
        store.config.delete_domain(rig.created.domain.id, false).await.expect("the domain is deleted");
        assert!(rig.verification.check(rig.created.domain.id).await.expect("the check ends").is_none());
        assert!(rig.verification.check(ids::new_id()).await.expect("the check ends").is_none());
        assert!(domains(&store).await.is_empty());
    }

    async fn the_mx_is_planned_while_the_domain_receives_mail(store) {
        let rig = Verified::of(&store).await;
        let domain = &rig.created.domain;
        let has_inbound_mx = async || {
            let plan = rig.verification.plan(domain, &keys(&store, domain.id).await).await;
            plan.expect("the records are planned").iter().any(|record| record.purpose == RecordPurpose::InboundMx)
        };
        assert!(!has_inbound_mx().await);
        for enabled in [true, false] {
            let disabled = InboundDomainSettings::disabled(domain.id, domain.tenant_id, store.now());
            let settings = InboundDomainSettings { enabled, ..disabled };
            store.config.upsert_inbound_settings(&settings).await.expect("the settings are saved");
            assert_eq!(has_inbound_mx().await, enabled);
        }
    }
}

#[test]
fn the_report_of_a_domain_says_where_to_add_and_check_the_records() {
    let report = zone_file::report(DOMAIN, &[]);
    assert!(report.starts_with("DNS records to create for example.com."));
    assert!(report.contains("Domains > example.com > Check DNS"));
}
