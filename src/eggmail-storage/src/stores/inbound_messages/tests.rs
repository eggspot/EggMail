use std::ops::Range;

use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

use super::{ExpiringRow, MAX_BATCH_BYTES, MAX_EXCEPTIONS, Scope, scopes_of_other_domains, within_byte_budget};

fn rows(sizes: &[i64]) -> Vec<ExpiringRow> {
    sizes
        .iter()
        .map(|size| ExpiringRow { id: Uuid::nil(), received_at: datetime!(2026-10-12 12:30 UTC), size: *size })
        .collect()
}

#[test]
fn one_batch_of_deletes_stays_within_its_bytes_and_always_moves_on() {
    let half = MAX_BATCH_BYTES / 2;
    for (sizes, expected) in [
        ([].as_slice(), 0),
        (&[1, 2, 3], 3),
        (&[half, half, 1], 2),
        (&[half, half + 1, 1], 1),
        (&[MAX_BATCH_BYTES + 1, 1], 1),
    ] {
        assert_eq!(within_byte_budget(&rows(sizes)).len(), expected, "{sizes:?}");
    }
}

#[test]
fn many_domains_with_their_own_days_are_left_out_in_ranges_that_cover_every_other_domain_once() {
    let ids = |numbers: Range<u128>| numbers.map(|number| Uuid::from_u128(number * 2)).collect::<Vec<_>>();
    for (own, expected_ranges) in [(0, 1), (1, 1), (1000, 1), (1001, 2), (2500, 3)] {
        let mut shuffled = ids(0..own);
        shuffled.reverse();
        let scopes = scopes_of_other_domains(shuffled, OffsetDateTime::UNIX_EPOCH);
        assert_eq!(scopes.len(), expected_ranges);
        let times_covered = |domain_id: Uuid| {
            let covers = |scope: &&Scope| match scope {
                Scope::OfOtherDomains { after, up_to, except, .. } => {
                    assert!(except.len() <= MAX_EXCEPTIONS);
                    after.is_none_or(|after| domain_id > after)
                        && up_to.is_none_or(|up_to| domain_id <= up_to)
                        && !except.contains(&domain_id)
                }
                _ => false,
            };
            scopes.iter().filter(covers).count()
        };
        assert!(ids(0..own).into_iter().all(|domain_id| times_covered(domain_id) == 0));
        let others = [0, 1, 999, 1000, 1001, 1999, 2000, 2499, 2500, 9000];
        assert!(others.into_iter().all(|number| times_covered(Uuid::from_u128(number * 2 + 1)) == 1));
    }
}
