use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::EmailAddress;
use eggmail_dsn::{BounceTokens, DestinationCheck, KeyRing};
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

use super::{AddressKey, BounceAddressCache};

const TENANT: Uuid = Uuid::from_u128(0xa);
const OTHER_TENANT: Uuid = Uuid::from_u128(0xb);
const DOMAIN: Uuid = Uuid::from_u128(0xd1 << 120);
const OTHER_DOMAIN: Uuid = Uuid::from_u128(0xd2 << 120);
const HOST: &str = "bounces.egg.test";
const DESTINATION: &str = "dest.example";
const TEN_PAST: OffsetDateTime = datetime!(2026-10-15 10:10 UTC);
const HOUR: Duration = Duration::from_secs(3_600);

#[derive(Clone, Copy)]
struct Wanted {
    tenant_id: Uuid,
    domain_id: Uuid,
    host: &'static str,
    destination: &'static str,
    now: OffsetDateTime,
}

const USUAL: Wanted =
    Wanted { tenant_id: TENANT, domain_id: DOMAIN, host: HOST, destination: DESTINATION, now: TEN_PAST };

struct Rig {
    cache: BounceAddressCache,
    created: Cell<usize>,
}

impl Rig {
    fn new() -> Self {
        Self { cache: BounceAddressCache::default(), created: Cell::new(0) }
    }

    fn address(&self, tokens: &BounceTokens, wanted: Wanted) -> EmailAddress {
        let Wanted { tenant_id, domain_id, host, destination, now } = wanted;
        let key = AddressKey {
            key_id: tokens.active_key_id(),
            tenant_id,
            domain_id,
            host: Arc::from(host),
            destination: destination.to_owned(),
            hour: BounceTokens::hour_stamp(now),
        };
        let address = self.cache.get_or_create(key, || {
            self.created.set(self.created.get() + 1);
            EmailAddress::parse(&tokens.address(tenant_id, domain_id, host, now, Some(destination)), true).ok()
        });
        address.expect("an address")
    }
}

fn tokens(active_id: u8) -> BounceTokens {
    let keys = [(1, KeyRing::generate_key()), (2, KeyRing::generate_key())];
    BounceTokens::new(Arc::new(KeyRing::new(&keys, active_id).expect("a valid ring")))
}

#[test]
fn an_address_is_made_once_per_tenant_domain_host_destination_and_hour() {
    let (rig, tokens) = (Rig::new(), tokens(1));
    let first = rig.address(&tokens, USUAL);
    assert_eq!(first, rig.address(&tokens, Wanted { now: datetime!(2026-10-15 10:59 UTC), ..USUAL }));
    assert_eq!(1, rig.created.get());

    let others = [
        Wanted { tenant_id: OTHER_TENANT, ..USUAL },
        Wanted { domain_id: OTHER_DOMAIN, ..USUAL },
        Wanted { host: "bounce.example.com", ..USUAL },
        Wanted { destination: "other.example", ..USUAL },
        Wanted { now: datetime!(2026-10-15 11:00 UTC), ..USUAL },
    ];
    for (index, wanted) in others.into_iter().enumerate() {
        let address = rig.address(&tokens, wanted);
        assert_ne!(first, address, "case {index}");
        assert_eq!(address, rig.address(&tokens, wanted), "case {index}");
        assert_eq!(index + 2, rig.created.get(), "case {index}");
        assert_eq!(wanted.host, address.domain());

        let token = tokens.decode(address.local_part(), wanted.now, HOUR).expect("a valid token");
        assert_eq!(wanted.tenant_id, token.tenant_id);
        assert!(token.is_for_domain(wanted.domain_id));
        assert_eq!(DestinationCheck::Match, tokens.check_destination(&token, wanted.destination));
    }

    assert_eq!(first, rig.address(&tokens, USUAL), "the earlier hour is still remembered");
    assert_eq!(6, rig.created.get());
}

#[test]
fn an_address_signed_with_one_key_is_never_served_for_another_active_key() {
    let (rig, before, after) = (Rig::new(), tokens(1), tokens(2));
    let first = rig.address(&before, USUAL);
    let second = rig.address(&after, USUAL);
    assert_ne!(first, second);
    assert!(after.decode(first.local_part(), TEN_PAST, HOUR).is_none());
    assert!(after.decode(second.local_part(), TEN_PAST, HOUR).is_some());
}

#[test]
fn an_address_that_could_not_be_made_is_not_remembered_and_the_table_stays_bounded() {
    let cache = BounceAddressCache::holding(3);
    let key = |hour| AddressKey {
        key_id: 1,
        tenant_id: TENANT,
        domain_id: DOMAIN,
        host: Arc::from("h"),
        destination: "d".to_owned(),
        hour,
    };
    assert!(cache.get_or_create(key(0), || None).is_none());
    assert_eq!(0, cache.lock().len());
    for hour in 0..20 {
        let expected = format!("b+h{hour}@{HOST}");
        let address = cache.get_or_create(key(hour), || EmailAddress::parse(&expected, true).ok());
        assert_eq!(Some(expected), address.map(|address| address.as_str().to_owned()));
        assert!(cache.lock().len() <= 3);
    }
}
