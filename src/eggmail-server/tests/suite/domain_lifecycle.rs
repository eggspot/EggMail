use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use eggmail_delivery::DkimSigners;
use eggmail_dkim::{DkimResult, DkimVerifier, VerifierOptions, dns_record};
use eggmail_dns::RecordType;
use eggmail_server::domains::dkim_keys::{self, RETIREMENT_GRACE};
use eggmail_server::domains::records::{ExpectedRecord, RecordPurpose, RecordValue};
use eggmail_server::domains::verification::DomainVerification;
use eggmail_storage::records::{DkimKey, Domain, DomainStatus};
use eggmail_testkit::{PlainSecrets, StaticDns, accelerated};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::domain_records::{DOMAIN, new_public_key};
use crate::domain_registration::{registrar, verification};
use crate::stores::{DAY, HOUR, MINUTE, SECOND, START, TestStore, only};

const FIRST_CHECK_AFTER: Duration = Duration::from_secs(90);
const MESSAGE: &[u8] = b"From: news@example.com\r\nSubject: signed\r\n\r\nbody\r\n";
const CHECKED_TYPES: [RecordType; 4] = [RecordType::TXT, RecordType::CNAME, RecordType::MX, RecordType::PTR];

struct Customer {
    store: TestStore,
    dns: Arc<StaticDns>,
    verification: DomainVerification,
    domain_id: Uuid,
}

impl Customer {
    async fn register(store: TestStore) -> Self {
        let tenant = store.add_tenant("Acme", START, true).await;
        let created = registrar(&store).register(tenant.id, DOMAIN).await.expect("the domain is registered");
        let dns = Arc::new(StaticDns::default());
        let verification = verification(&store, &dns);
        Self { store, dns, verification, domain_id: created.domain.id }
    }

    async fn verified(store: TestStore) -> Self {
        let customer = Self::register(store).await;
        customer.publish().await;
        assert_eq!(customer.next_check().await.status, DomainStatus::Verified);
        customer
    }

    async fn restart(self) -> Self {
        let store = self.store.reopen().await;
        Self { verification: verification(&store, &self.dns), store, dns: self.dns, domain_id: self.domain_id }
    }

    async fn domain(&self) -> Domain {
        let domain = self.store.config.domain(self.domain_id).await.expect("the domain is readable");
        domain.expect("the domain exists")
    }

    async fn keys(&self) -> Vec<DkimKey> {
        self.store.config.dkim_keys(self.domain_id).await.expect("the keys are readable")
    }

    async fn active_key(&self) -> DkimKey {
        only(self.keys().await.into_iter().filter(|key| key.active).collect())
    }

    async fn plan(&self) -> Vec<ExpectedRecord> {
        let plan = self.verification.plan(&self.domain().await, &self.keys().await).await;
        plan.expect("the records are planned")
    }

    async fn publish(&self) {
        for record in self.plan().await {
            self.dns.remove(&record.host);
            match &record.value {
                RecordValue::Txt(text) => {
                    self.dns.txt(&record.host, text);
                }
                RecordValue::Cname(target) => {
                    self.dns.cname(&record.host, target);
                }
                RecordValue::Mx { .. } | RecordValue::Srv { .. } | RecordValue::Ptr(_) => {}
            }
        }
    }

    async fn unpublish(&self, purpose: RecordPurpose) {
        for record in self.plan().await.iter().filter(|record| record.purpose == purpose) {
            self.dns.remove(&record.host);
        }
    }

    async fn lose_the_name_servers(&self) {
        for record in self.plan().await {
            for record_type in CHECKED_TYPES {
                self.dns.fail(&record.host, record_type);
            }
        }
    }

    async fn repair_the_name_servers(&self) {
        for record in self.plan().await {
            for record_type in CHECKED_TYPES {
                self.dns.repair(&record.host, record_type);
            }
        }
    }

    async fn rotate(&self) -> DkimKey {
        let selector = dkim_keys::next_selector(&self.keys().await, self.store.now());
        let created = dkim_keys::create(self.domain_id, selector, Arc::new(PlainSecrets), self.store.now(), false);
        let key = created.await.expect("a key is created");
        self.store.config.add_dkim_key(&key).await.expect("the key is saved");
        let soon = self.verification.registrar().schedule.first_check_at(self.store.now());
        let domain = Domain { next_check_at: Some(soon), ..self.domain().await };
        self.store.config.upsert_domain(&domain).await.expect("the domain is saved");
        key
    }

    fn host_of(key: &DkimKey) -> String {
        dns_record::name(DOMAIN, &key.selector)
    }

    async fn signed_message(&self) -> Vec<u8> {
        let clock = self.store.clock.clone();
        let signers = DkimSigners::new(self.store.config.clone(), Arc::new(PlainSecrets), clock, Duration::ZERO);
        let signer = signers.signer_for(DOMAIN).await.expect("the key is usable").expect("the domain has a key");
        let signature = signer.signature_of(MESSAGE).expect("the message is signed");
        [signature.as_slice(), MESSAGE].concat()
    }

    async fn is_genuine(&self, message: &[u8]) -> bool {
        let verifier = DkimVerifier::new(self.dns.clone(), self.store.clock.clone(), VerifierOptions::default());
        let results = verifier.verify(message).await;
        !results.is_empty() && results.iter().all(DkimResult::is_pass)
    }

    fn move_to(&self, at: OffsetDateTime) {
        self.store.clock.advance(Duration::try_from(at - self.store.now()).expect("time only moves on"));
    }

    async fn next_check(&self) -> Domain {
        self.move_to(self.domain().await.next_check_at.expect("a check is planned"));
        assert_eq!(self.verification.check_due_domains().await.expect("the check runs"), 1);
        self.domain().await
    }

    async fn checks_until(&self, end: OffsetDateTime) -> Vec<Domain> {
        let mut checks = Vec::new();
        while self.domain().await.next_check_at.is_some_and(|next| next <= end) {
            checks.push(self.next_check().await);
        }

        self.move_to(end);
        checks
    }

    async fn checks_for(&self, time: Duration) -> Vec<Domain> {
        self.checks_until(self.store.now() + time).await
    }

    async fn signs_genuinely_after_every_check_for(&self, time: Duration) -> usize {
        let end = self.store.now() + time;
        let mut checks = 0;
        while self.domain().await.next_check_at.is_some_and(|next| next <= end) {
            let domain = self.next_check().await;
            checks += 1;
            assert_eq!((domain.status, domain.sending_paused), (DomainStatus::Verified, false));
            self.active_key().await;
            assert!(dkim_keys::published(&self.keys().await, self.store.now()).len() <= 2);
            assert!(self.is_genuine(&self.signed_message().await).await, "at {}", self.store.now());
        }

        self.move_to(end);
        checks
    }
}

on_both_stores! {
    async fn a_year_of_key_rotations_never_leaves_mail_with_a_bad_signature(store) {
        let mut customer = Customer::verified(store).await;
        let rotations = accelerated::scaled(4);
        let mut checks = 0;
        for rotation in 1..=rotations {
            let old = customer.active_key().await;
            checks += customer.signs_genuinely_after_every_check_for(80 * DAY).await;
            let new = customer.rotate().await;
            let host = Customer::host_of(&new);
            checks += customer.signs_genuinely_after_every_check_for(6 * HOUR).await;
            customer.dns.txt(&host, &dns_record::value(&new_public_key()));
            checks += customer.signs_genuinely_after_every_check_for(2 * DAY).await;
            assert_eq!(customer.active_key().await.id, old.id);

            customer.lose_the_name_servers().await;
            assert!(!customer.checks_for(30 * HOUR).await.is_empty());
            assert_eq!(customer.active_key().await.id, old.id);
            customer.repair_the_name_servers().await;

            let published_at = customer.store.now();
            customer.publish().await;
            let earlier_mail = customer.signed_message().await;
            while customer.active_key().await.id == old.id {
                customer.next_check().await;
                checks += 1;
            }

            let switched_at = customer.store.now();
            assert!(switched_at - published_at <= 25 * HOUR);
            assert_eq!(customer.active_key().await.id, new.id);
            let retired = customer.keys().await.into_iter().find(|key| key.id == old.id).expect("the old key is kept");
            assert_eq!(retired.retired_at, Some(switched_at));

            if rotation == 1 {
                customer = customer.restart().await;
            }

            let old_host = Customer::host_of(&old);
            let is_listed = async |customer: &Customer| {
                customer.plan().await.iter().any(|record| record.host == old_host)
            };
            checks += customer.signs_genuinely_after_every_check_for(RETIREMENT_GRACE - SECOND).await;
            assert!(is_listed(&customer).await);
            assert!(customer.is_genuine(&earlier_mail).await);
            customer.move_to(switched_at + RETIREMENT_GRACE);
            assert!(!is_listed(&customer).await);
            customer.dns.remove(&old_host);
            assert!(!customer.is_genuine(&earlier_mail).await);
        }

        let keys = customer.keys().await;
        assert_eq!(keys.len(), rotations + 1);
        assert_eq!(keys.iter().map(|key| &key.selector).collect::<HashSet<_>>().len(), keys.len());
        assert!((rotations * 85..=rotations * 100).contains(&checks), "{checks} checks");
    }

    async fn a_verified_domain_is_checked_once_a_day(store) {
        let customer = Customer::register(store).await;
        customer.publish().await;
        let first = customer.next_check().await;
        assert_eq!(first.last_checked_at, Some(START + FIRST_CHECK_AFTER));
        assert_eq!(first.status, DomainStatus::Verified);
        let checks = customer.checks_for(30 * DAY).await;
        assert_eq!(checks.len(), 30);
        let mut expected_at = START + FIRST_CHECK_AFTER;
        for check in checks {
            expected_at += DAY;
            assert_eq!((check.status, check.last_checked_at), (DomainStatus::Verified, Some(expected_at)));
        }
    }

    async fn a_lost_record_is_confirmed_before_sending_stops_three_days_later(store) {
        let customer = Customer::verified(store).await;
        customer.unpublish(RecordPurpose::Dkim).await;
        let noticed = customer.next_check().await;
        assert_eq!((noticed.status, noticed.consecutive_failures), (DomainStatus::Verified, 1));

        let confirmed = customer.next_check().await;
        assert_eq!(confirmed.last_checked_at, noticed.last_checked_at.map(|at| at + 15 * MINUTE));
        assert_eq!((confirmed.status, confirmed.consecutive_failures), (DomainStatus::TemporaryFailure, 2));
        assert!(!confirmed.sending_paused);

        let hourly = customer.checks_for(72 * HOUR).await;
        assert_eq!(hourly.len(), 72);
        let (failed, before) = hourly.split_last().expect("there were checks");
        assert!(before.iter().all(|check| check.status == DomainStatus::TemporaryFailure && !check.sending_paused));
        assert_eq!((failed.status, failed.sending_paused), (DomainStatus::Failed, true));
        assert_eq!(failed.last_checked_at, confirmed.last_checked_at.map(|at| at + 72 * HOUR));

        let daily = customer.checks_for(10 * DAY).await;
        assert_eq!(daily.len(), 10);
        assert!(daily.iter().all(|check| check.status == DomainStatus::Failed && check.sending_paused));

        customer.publish().await;
        let recovered = customer.next_check().await;
        assert_eq!((recovered.status, recovered.sending_paused), (DomainStatus::Verified, false));
        assert_eq!((recovered.consecutive_failures, recovered.temporary_failure_since), (0, None));
    }

    async fn a_record_that_is_back_within_three_days_never_stops_sending(store) {
        let customer = Customer::verified(store).await;
        customer.unpublish(RecordPurpose::ReturnPath).await;
        let without = customer.checks_for(DAY + 30 * HOUR).await;
        assert!(without.iter().any(|check| check.status == DomainStatus::TemporaryFailure));
        assert!(without.iter().all(|check| check.status != DomainStatus::Failed && !check.sending_paused));
        customer.publish().await;
        let recovered = customer.next_check().await;
        assert_eq!((recovered.status, recovered.consecutive_failures), (DomainStatus::Verified, 0));
    }

    async fn an_outage_of_the_name_servers_says_nothing_about_the_domain(store) {
        let customer = Customer::verified(store).await;
        customer.move_to(customer.domain().await.next_check_at.expect("a check is planned"));
        let before = customer.domain().await;
        customer.lose_the_name_servers().await;
        let checks = customer.checks_for(6 * HOUR).await;
        assert_eq!(checks.len(), 73);
        for check in &checks {
            assert_eq!((check.status, check.consecutive_failures), (before.status, 0));
            assert_eq!((check.sending_paused, check.temporary_failure_since), (false, None));
            assert!(check.return_path_verified);
        }

        customer.repair_the_name_servers().await;
        let after = customer.next_check().await;
        assert_eq!((after.status, after.consecutive_failures), (DomainStatus::Verified, 0));
        assert_eq!(after.next_check_at, after.last_checked_at.map(|at| at + DAY));
    }

    async fn a_domain_nobody_publishes_is_checked_less_and_less_and_never_failed(store) {
        let customer = Customer::register(store).await;
        let at_first = customer.checks_until(START + 15 * MINUTE).await;
        let on_the_first_day = customer.checks_for(DAY).await;
        let later = customer.checks_for(5 * DAY).await;
        assert_eq!((at_first.len(), on_the_first_day.len(), later.len()), (10, 96, 120));
        for check in [at_first, on_the_first_day, later].concat() {
            assert_eq!((check.status, check.sending_paused), (DomainStatus::Verifying, false));
        }
    }
}
