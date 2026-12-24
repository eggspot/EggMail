use std::collections::{HashMap, HashSet};

use eggmail_storage::records::{AcceptedMessage, ClaimedDelivery, DeliveryShares};
use uuid::Uuid;

use crate::harness::{DAY, HOUR, MINUTE, START, TENANT_A, TENANT_B, TestStore, only, together};

const SECOND: std::time::Duration = std::time::Duration::from_secs(1);
const MORE_TENANTS_THAN_ONE_CLAIM_LOOKS_AT: u32 = 300;

fn shares(running: &[(Uuid, usize)]) -> DeliveryShares {
    DeliveryShares { places: 32, max_share_percent: 75, running: running.iter().copied().collect() }
}

async fn queue_mail(store: &TestStore, tenant_id: Uuid, messages: u32) -> Vec<Uuid> {
    let mut ids = Vec::new();
    for number in 0..messages {
        let message = store.message_at(START + number * SECOND, &["rcpt@example.org"]);
        ids.push(store.accept(AcceptedMessage { tenant_id, ..message }).await.message_id);
    }

    ids
}

async fn claim_fairly(store: &TestStore, owner: &str, max: usize, running: &[(Uuid, usize)]) -> Vec<ClaimedDelivery> {
    let claimed = store.queue.claim_fairly(owner, max, START + HOUR, MINUTE, shares(running)).await;
    claimed.expect("deliveries are claimed")
}

fn messages_of(claimed: &[ClaimedDelivery], tenant_id: Uuid) -> Vec<Uuid> {
    let of_tenant = claimed.iter().filter(|delivery| delivery.tenant_id == tenant_id);
    of_tenant.map(|delivery| delivery.message_id).collect()
}

on_persistent_stores! {
    async fn a_large_mailing_does_not_delay_the_mail_of_other_tenants(store) {
        let mailing = queue_mail(&store, TENANT_A, 40).await;
        let message = store.message_at(START + 30 * MINUTE, &["late@example.org"]);
        let late = store.accept(AcceptedMessage { tenant_id: TENANT_B, ..message }).await;
        let claimed = claim_fairly(&store, "worker", 8, &[]).await;
        assert_eq!(messages_of(&claimed, TENANT_B), [late.message_id]);
        assert_eq!(messages_of(&claimed, TENANT_A), mailing[..7]);
    }

    async fn a_free_place_goes_to_the_tenant_with_the_fewest_running_deliveries(store) {
        queue_mail(&store, TENANT_A, 10).await;
        let waiting = queue_mail(&store, TENANT_B, 10).await;
        let claimed = claim_fairly(&store, "worker", 4, &[(TENANT_A, 5), (TENANT_B, 1)]).await;
        assert_eq!(messages_of(&claimed, TENANT_B), waiting[..4]);
        assert_eq!(claimed.len(), 4);
    }

    async fn a_tenant_leaves_places_for_others(store) {
        queue_mail(&store, TENANT_A, 20).await;
        for (owner, running, expected) in [("w-1", 24, 0), ("w-2", 21, 3), ("w-3", 0, 8), ("w-4", 22, 2)] {
            let claimed = claim_fairly(&store, owner, 8, &[(TENANT_A, running)]).await;
            assert_eq!(claimed.len(), expected, "{owner}");
        }

        let few = claim_fairly(&store, "w-5", 8, &[(TENANT_A, 23)]).await;
        assert_eq!(few.len(), 1);
    }

    async fn more_tenants_than_one_claim_looks_at_all_get_their_turn(store) {
        let mut waiting = HashSet::new();
        for number in 1..=MORE_TENANTS_THAN_ONE_CLAIM_LOOKS_AT {
            waiting.extend(queue_mail(&store, Uuid::from_u128(number.into()), 1).await);
        }

        loop {
            let claimed = claim_fairly(&store, "worker", 16, &[]).await;
            if claimed.is_empty() {
                break;
            }

            for delivery in claimed {
                assert!(waiting.remove(&delivery.message_id), "{} was claimed twice", delivery.message_id);
            }
        }

        assert!(waiting.is_empty(), "{} messages never had their turn", waiting.len());
    }

    async fn claims_at_the_same_time_never_share_a_delivery(store) {
        for tenant_id in [TENANT_A, TENANT_B, Uuid::nil()] {
            queue_mail(&store, tenant_id, 30).await;
        }

        let mut claims: HashMap<Uuid, usize> = HashMap::new();
        while claims.len() < 90 {
            let owners = ["w-1", "w-2", "w-3", "w-4"];
            let claimed = together(owners.iter().map(|owner| claim_fairly(&store, owner, 20, &[]))).await.concat();
            assert!(!claimed.is_empty(), "{} of 90 deliveries were claimed", claims.len());
            for delivery in claimed {
                *claims.entry(delivery.delivery_id).or_default() += 1;
            }
        }

        assert!(claims.values().all(|times| *times == 1));
    }

    async fn a_fair_claim_keeps_the_rules_of_a_claim(store) {
        let message = store.accept(store.message_at(START, &["rcpt@example.org"])).await;
        let claim = async |at| {
            let claimed = store.queue.claim_fairly("worker", 5, at, MINUTE, shares(&[])).await;
            claimed.expect("deliveries are claimed")
        };
        assert!(claim(START - SECOND).await.is_empty());
        assert!(!only(claim(START).await).possible_duplicate);
        assert!(claim(START + MINUTE - SECOND).await.is_empty());
        assert!(only(claim(START + MINUTE).await).possible_duplicate);
        assert!(claim(message.expires_at + DAY).await.is_empty());
    }
}

#[test]
fn the_share_of_a_tenant_shrinks_with_the_work_of_others() {
    let allowance = |running: &[(Uuid, usize)]| shares(running).allowance_of(TENANT_A);
    assert_eq!(allowance(&[]), 24);
    assert_eq!(allowance(&[(TENANT_A, 10)]), 14);
    assert_eq!(allowance(&[(TENANT_A, 30)]), 0);
    assert_eq!(allowance(&[(TENANT_B, 8)]), 18);
    assert_eq!(allowance(&[(TENANT_B, 31)]), 1);
    assert_eq!(allowance(&[(TENANT_B, 32)]), 0);
    let whole = DeliveryShares { max_share_percent: 100, ..shares(&[(TENANT_B, 8)]) };
    assert_eq!(whole.allowance_of(TENANT_A), 24);
}
