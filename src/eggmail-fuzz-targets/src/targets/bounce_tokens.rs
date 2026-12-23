use std::sync::{Arc, LazyLock};
use std::time::Duration as MaxAge;

use eggmail_core::host_names;
use eggmail_dsn::{BounceTokens, DestinationCheck, KeyRing};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use uuid::{Uuid, uuid};

use crate::text::utf8_or_latin1;

const NOW: OffsetDateTime = datetime!(2026-10-13 12:00 UTC);
const MAX_AGE: MaxAge = MaxAge::from_secs(14 * 24 * 60 * 60);
const FIRST_TENANT: Uuid = uuid!("0192a5c0-0000-7000-8000-000000000001");
const SECOND_TENANT: Uuid = uuid!("0192a5c0-0000-7000-8000-0000000000b2");
const FIRST_DOMAIN: Uuid = uuid!("0192a5c0-1111-7000-8000-00000000000a");
const SECOND_DOMAIN: Uuid = uuid!("0192a5c0-2222-7000-8000-00000000000b");
const ACTIVE_KEY: u8 = 0;
const RETIRED_KEY: u8 = 3;

static TOKENS: LazyLock<BounceTokens> =
    LazyLock::new(|| tokens(&[(ACTIVE_KEY, active_key()), (RETIRED_KEY, retired_key())], ACTIVE_KEY));
static ISSUED: LazyLock<Vec<IssuedToken>> = LazyLock::new(issue);

#[derive(Debug)]
struct IssuedToken {
    local_part: String,
    tenant: Uuid,
    domain: Uuid,
    destination: Option<&'static str>,
    is_current: bool,
}

pub fn active_key() -> Vec<u8> {
    (0..32).map(|index| index * 7 + 1).collect()
}

pub fn retired_key() -> Vec<u8> {
    (0..32).map(|index| 255 - index).collect()
}

fn tokens(keys: &[(u8, Vec<u8>)], active: u8) -> BounceTokens {
    BounceTokens::new(Arc::new(KeyRing::new(keys, active).expect("a key ring")))
}

fn issue() -> Vec<IssuedToken> {
    let before_the_rotation = tokens(&[(RETIRED_KEY, retired_key())], RETIRED_KEY);
    let issue_with = |tokens: &BounceTokens, tenant, domain, age: Duration, destination, is_current| IssuedToken {
        local_part: tokens.local_part(tenant, domain, NOW - age, destination),
        tenant,
        domain,
        destination,
        is_current,
    };
    let (now, retired) = (&*TOKENS, &before_the_rotation);
    vec![
        issue_with(now, FIRST_TENANT, FIRST_DOMAIN, Duration::ZERO, Some("gmail.com"), true),
        issue_with(now, FIRST_TENANT, FIRST_DOMAIN, Duration::ZERO, None, true),
        issue_with(now, SECOND_TENANT, SECOND_DOMAIN, Duration::days(13), Some("bücher.example"), true),
        issue_with(now, SECOND_TENANT, FIRST_DOMAIN, Duration::minutes(-50), Some("example.net"), true),
        issue_with(retired, FIRST_TENANT, SECOND_DOMAIN, Duration::days(2), Some("example.org"), true),
        issue_with(retired, SECOND_TENANT, SECOND_DOMAIN, Duration::days(1), None, true),
        issue_with(now, FIRST_TENANT, FIRST_DOMAIN, Duration::days(15), Some("gmail.com"), false),
        issue_with(now, FIRST_TENANT, SECOND_DOMAIN, Duration::hours(-3), None, false),
    ]
}

pub fn issued_local_parts() -> impl Iterator<Item = &'static str> {
    ISSUED.iter().map(|issued| issued.local_part.as_str())
}

pub(crate) fn run(input: &[u8]) {
    let text = utf8_or_latin1(input);
    let (local_part, domain) = match text.rsplit_once('@') {
        Some((local_part, domain)) => (local_part, Some(domain)),
        None => (&*text, None),
    };
    let issued = ISSUED.iter().find(|issued| issued.local_part.eq_ignore_ascii_case(local_part));
    let Some(token) = TOKENS.decode(local_part, NOW, MAX_AGE) else {
        assert!(issued.is_none_or(|issued| !issued.is_current), "a valid token was refused: {issued:?}");
        return;
    };
    let issued = issued.unwrap_or_else(|| panic!("{local_part:?} was never issued"));
    assert!(issued.is_current, "an expired token decoded: {issued:?}");
    assert_eq!(token.tenant_id, issued.tenant);
    assert!(token.is_for_domain(issued.domain), "{token:?} is for another domain than {issued:?}");
    assert!([ACTIVE_KEY, RETIRED_KEY].contains(&token.key_id), "key {} is not in the ring", token.key_id);
    assert_eq!(token.destination_tag.is_some(), issued.destination.is_some());
    if let Some(domain) = domain {
        match (TOKENS.check_destination(&token, domain), issued.destination) {
            (DestinationCheck::Unbound, None) | (DestinationCheck::Mismatch, Some(_)) => {}
            (DestinationCheck::Match, Some(destination)) => {
                assert_eq!(comparable(domain), comparable(destination), "{domain} passed for {destination}");
            }
            (check, destination) => panic!("{check:?} for a token of {destination:?}"),
        }
    }
}

fn comparable(domain: &str) -> String {
    let domain = domain.trim().trim_end_matches('.');
    host_names::normalize(domain).unwrap_or_else(|| domain.to_lowercase())
}
