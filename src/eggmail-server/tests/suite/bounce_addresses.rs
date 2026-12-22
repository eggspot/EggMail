use std::net::IpAddr;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_dsn::BounceTokens;
use eggmail_server::bounces::lookup_budget::PER_CLIENT_AND_SECOND;
use eggmail_server::bounces::{AddressKind, BounceAddresses};
use eggmail_storage::records::{Domain, DomainStatus, Tenant};

use crate::intake_rig::{BOUNCE_DOMAIN, address, bounce_tokens, domain_of};
use crate::stores::{MINUTE, START, TestStore};

const CLIENT: IpAddr = IpAddr::V4(std::net::Ipv4Addr::new(203, 0, 113, 9));
const HOST: &str = "bounce.dedicated.example";

struct ReturnPaths {
    store: TestStore,
    tenant: Tenant,
    domain: Domain,
    tokens: BounceTokens,
    addresses: BounceAddresses,
}

impl ReturnPaths {
    async fn new(store: TestStore) -> Self {
        let tenant = store.add_tenant("Acme", START, true).await;
        let domain = Domain {
            return_path_host: Some("Bounce.Dedicated.example.".to_owned()),
            return_path_verified: true,
            ..domain_of(&tenant, "dedicated.example", DomainStatus::Verified)
        };
        let domain = store.save_domain(domain).await;
        let tokens = bounce_tokens();
        let (config, clock) = (store.config.clone(), store.clock.clone());
        let addresses = BounceAddresses::new(Some(" Bounces.egg.test. "), tokens.clone(), config, clock);
        Self { store, tenant, domain, tokens, addresses }
    }

    fn token_at(&self, host: &str) -> String {
        self.tokens.address(self.tenant.id, ids::new_id(), host, self.store.now(), Some("dest.example"))
    }

    async fn try_classify(&self, recipient: &str) -> Option<AddressKind> {
        self.addresses.classify(&address(recipient), CLIENT).await.ok()
    }

    async fn classify(&self, recipient: &str) -> AddressKind {
        self.try_classify(recipient).await.expect("the address is classified")
    }
}

on_both_stores! {
    async fn an_address_is_a_bounce_address_by_its_host_and_its_token(store) {
        let paths = ReturnPaths::new(store).await;
        let cases = [
            (paths.token_at(BOUNCE_DOMAIN), AddressKind::Bounce),
            (paths.token_at("BOUNCES.EGG.TEST"), AddressKind::Bounce),
            ("Postmaster@bounces.egg.test".to_owned(), AddressKind::Bounce),
            ("abuse@bounces.egg.test".to_owned(), AddressKind::Bounce),
            ("someone@bounces.egg.test".to_owned(), AddressKind::Refused),
            (paths.token_at(HOST), AddressKind::Bounce),
            (format!("someone@{HOST}"), AddressKind::Refused),
            (format!("postmaster@{HOST}"), AddressKind::Refused),
            (paths.token_at("dedicated.example"), AddressKind::NotABounceAddress),
            (paths.token_at("bounce.nosuch.example"), AddressKind::NotABounceAddress),
        ];
        for (recipient, kind) in cases {
            assert_eq!(paths.classify(&recipient).await, kind, "{recipient}");
        }
    }

    async fn an_answer_is_remembered_for_a_minute(store) {
        let paths = ReturnPaths::new(store).await;
        let recipient = paths.token_at(HOST);
        assert_eq!(paths.classify(&recipient).await, AddressKind::Bounce);
        paths.store.save_domain(Domain { return_path_verified: false, ..paths.domain.clone() }).await;
        paths.store.pass(MINUTE - Duration::from_secs(1));
        assert_eq!(paths.classify(&recipient).await, AddressKind::Bounce);
        paths.store.pass(Duration::from_secs(1));
        assert_eq!(paths.classify(&recipient).await, AddressKind::NotABounceAddress);
        paths.store.storage.close().await;
        assert_eq!(paths.classify(&recipient).await, AddressKind::NotABounceAddress);
    }

    async fn an_address_without_a_genuine_token_costs_no_lookup(store) {
        let paths = ReturnPaths::new(store).await;
        let forged = bounce_tokens().address(paths.tenant.id, ids::new_id(), HOST, START, Some("dest.example"));
        for recipient in [forged, format!("someone@{HOST}")] {
            assert_eq!(paths.classify(&recipient).await, AddressKind::NotABounceAddress, "{recipient}");
        }

        assert_eq!(paths.addresses.lookup_budget().tracked_clients(), 0);
    }

    async fn a_failed_lookup_is_not_remembered(store) {
        let paths = ReturnPaths::new(store).await;
        for number in 0..PER_CLIENT_AND_SECOND {
            let recipient = paths.token_at(&format!("bounce.unknown{number}.example"));
            assert_eq!(paths.classify(&recipient).await, AddressKind::NotABounceAddress);
        }

        let recipient = paths.token_at(HOST);
        assert_eq!(paths.try_classify(&recipient).await, None);
        paths.store.pass(Duration::from_secs(1));
        assert_eq!(paths.classify(&recipient).await, AddressKind::Bounce);
    }

    async fn without_a_bounce_domain_there_are_no_bounce_addresses(store) {
        let paths = ReturnPaths::new(store).await;
        for shared_domain in [None, Some("")] {
            let (config, clock) = (paths.store.config.clone(), paths.store.clock.clone());
            let addresses = BounceAddresses::new(shared_domain, paths.tokens.clone(), config, clock);
            let kind = addresses.classify(&address(&paths.token_at(HOST)), CLIENT).await;
            assert_eq!(kind.expect("no lookup is needed"), AddressKind::NotABounceAddress);
        }
    }
}
