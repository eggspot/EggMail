use std::collections::BTreeMap;
use std::slice;

use eggmail_core::ids;
use eggmail_storage::records::{ApiKey, CounterScope, CounterWindow, DkimKey, DomainStatus, Setting, SmtpCredential};
use eggmail_testkit::Random;

use crate::configuration::{api_key, dkim_key, domain, smtp_credential, suppression, tenant};
use crate::harness::{START, TENANT_A, TENANT_B, TestStore};
use crate::runtime_state::counter;

const SAVED: &str = "the configuration is saved";
const READABLE: &str = "the configuration is readable";

#[derive(Default)]
pub(crate) struct SavedConfiguration {
    changes: usize,
    tenant_slugs: Vec<String>,
    credentials: Vec<SmtpCredential>,
    api_keys: Vec<(ApiKey, bool)>,
    domains: Vec<(String, DkimKey)>,
    suppressions: BTreeMap<String, bool>,
    settings: BTreeMap<String, String>,
    sent: i64,
}

impl SavedConfiguration {
    pub(crate) async fn change(&mut self, store: &TestStore, random: &mut Random) -> String {
        self.changes += 1;
        let number = self.changes;
        match random.below(7) {
            0 => self.add_tenant(store, number).await,
            1 => self.add_credential(store, number).await,
            2 => self.add_api_key(store, random, number).await,
            3 => self.add_domain(store, number).await,
            4 => self.toggle_suppression(store, number).await,
            5 => self.change_setting(store, number).await,
            _ => self.count_sent(store, random).await,
        }
    }

    async fn add_tenant(&mut self, store: &TestStore, number: usize) -> String {
        let tenant = tenant(ids::new_id(), &format!("tenant-{number}"));
        store.config.upsert_tenant(&tenant).await.expect(SAVED);
        self.tenant_slugs.push(tenant.slug.clone());
        format!("save tenant {}", tenant.slug)
    }

    async fn add_credential(&mut self, store: &TestStore, number: usize) -> String {
        let user_name = format!("user-{number}");
        let password_hash = format!("hash-{number}");
        let credential = SmtpCredential { user_name, password_hash, ..smtp_credential() };
        store.config.upsert_smtp_credential(&credential).await.expect(SAVED);
        let change = format!("save SMTP credential {}", credential.user_name);
        self.credentials.push(credential);
        change
    }

    async fn add_api_key(&mut self, store: &TestStore, random: &mut Random, number: usize) -> String {
        let key = ApiKey { name: format!("key-{number}"), key_hash: random.bytes(32), ..api_key() };
        store.config.add_api_key(&key).await.expect(SAVED);
        let is_revoked = random.chance(3);
        if is_revoked {
            assert!(store.config.revoke_api_key(TENANT_A, key.id, store.now()).await.expect(SAVED));
        }

        let change = format!("save API key {} (revoked: {is_revoked})", key.name);
        self.api_keys.push((key, is_revoked));
        change
    }

    async fn add_domain(&mut self, store: &TestStore, number: usize) -> String {
        let mut domain = domain(&format!("domain-{number}.example"), TENANT_A);
        domain.status = DomainStatus::Verified;
        store.config.upsert_domain(&domain).await.expect(SAVED);
        let key = dkim_key(domain.id, &format!("s{number}"), true, START);
        store.config.add_dkim_key(&key).await.expect(SAVED);
        let change = format!("save domain {}", domain.name);
        self.domains.push((domain.name, key));
        change
    }

    async fn toggle_suppression(&mut self, store: &TestStore, number: usize) -> String {
        let address = format!("manual{}@blocked.example", number % 5);
        let is_present = self.suppressions.entry(address.clone()).or_default();
        *is_present = !*is_present;
        if *is_present {
            store.config.add_suppression(&suppression(TENANT_B, &address)).await.expect(SAVED);
        } else {
            assert!(store.config.remove_suppression(TENANT_B, &address).await.expect(SAVED));
        }

        format!("suppress {address}: {is_present}")
    }

    async fn change_setting(&mut self, store: &TestStore, number: usize) -> String {
        let key = format!("setting-{}", number % 4);
        let value_json = format!("{{\"value\":{number}}}");
        let setting = Setting { key: key.clone(), tenant_id: None, value_json, updated_at: store.now() };
        store.config.set_setting(&setting).await.expect(SAVED);
        let change = format!("save {key}");
        self.settings.insert(key, setting.value_json);
        change
    }

    async fn count_sent(&mut self, store: &TestStore, random: &mut Random) -> String {
        let count = random.in_range(1..5) as i64;
        let changes = [counter(CounterScope::Tenant, CounterWindow::Hour, 100, count)];
        store.config.add_sending_counters(&changes, 0, 0).await.expect(SAVED);
        self.sent += count;
        format!("count {count} sent messages")
    }

    pub(crate) async fn check(&self, store: &TestStore) {
        for slug in &self.tenant_slugs {
            assert!(store.config.tenant_by_slug(slug).await.expect(READABLE).is_some(), "tenant {slug}");
        }

        for credential in &self.credentials {
            let found = store.config.find_smtp_credential(&credential.user_name).await.expect(READABLE);
            assert_eq!(found.as_ref(), Some(credential));
        }

        for (key, is_revoked) in &self.api_keys {
            let found = store.config.find_api_key(&key.key_hash).await.expect(READABLE).expect("the key is kept");
            assert_eq!((found.id, found.revoked_at.is_some()), (key.id, *is_revoked), "{}", key.name);
        }

        for (name, key) in &self.domains {
            assert!(store.config.find_domain(name).await.expect(READABLE).is_some(), "{name}");
            assert_eq!(store.config.dkim_keys(key.domain_id).await.expect(READABLE), slice::from_ref(key), "{name}");
        }

        for (address, is_present) in &self.suppressions {
            let found = store.config.is_suppressed(TENANT_B, address).await.expect(READABLE);
            assert_eq!(found, *is_present, "{address}");
        }

        let settings = store.config.settings(None).await.expect(READABLE);
        let settings: BTreeMap<String, String> =
            settings.into_iter().map(|setting| (setting.key, setting.value_json)).collect();
        assert_eq!(settings, self.settings);
        let counters = store.config.sending_counters(0, 0).await.expect(READABLE);
        assert_eq!(counters.iter().map(|counter| counter.count).sum::<i64>(), self.sent);
    }
}
