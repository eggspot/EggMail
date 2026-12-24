use eggmail_core::{ids, timestamps};
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{StatCounter, StatKey, Tenant};
use serde_json::json;
use time::OffsetDateTime;

use crate::api_rig::{ApiRig, items_of, texts_of, with_settings};
use crate::stores::{DAY, HOUR, MINUTE, START, TestStore};

const STATISTICS: &str = "/api/v1/stats";
const RECENT_EVENTS: &str = "/api/v1/stats/recent-events";

fn at(time: OffsetDateTime) -> String {
    timestamps::iso_milliseconds(time)
}

impl TestStore {
    fn count(&self, tenant: &Tenant, sending: &str, recipient: &str, counts: &[(StatCounter, i64)]) {
        for (counter, count) in counts {
            let key = StatKey {
                hour_start: START - 30 * MINUTE,
                tenant_id: tenant.id,
                sending_domain: sending.to_owned(),
                recipient_domain: recipient.to_owned(),
            };
            self.statistics.add(key, *counter, *count);
        }
    }

    async fn flush(&self) {
        self.statistics.flush().await.expect("the statistics are saved");
    }
}

impl ApiRig {
    async fn with_counts(store: TestStore) -> Self {
        let rig = Self::new(store).await;
        let counts = [(StatCounter::Accepted, 10), (StatCounter::Delivered, 8), (StatCounter::HardBounce, 1)];
        rig.count(&rig.acme, "example.com", "gmail.com", &counts);
        rig.count(&rig.acme, "mail.example.com", "outlook.com", &[(StatCounter::Accepted, 3)]);
        rig.count(&rig.globex, "globex.test", "gmail.com", &[(StatCounter::Accepted, 99)]);
        rig.flush().await;
        rig
    }
}

on_both_stores! {
    async fn statistics_are_counted_per_hour_and_domain(store) {
        let rig = ApiRig::with_counts(store).await;
        let answer = rig.acme_key().await.get(STATISTICS).await.is_ok();
        assert_eq!(answer["granularity"], "hour");
        let rows = items_of(&answer["rows"]);
        assert_eq!(rows.len(), 2, "only the rows of the tenant");
        let gmail = rows.iter().find(|row| row["recipientDomain"] == "gmail.com").expect("a row for Gmail");
        let expected = json!({
            "period": "2026-10-12T12:00:00.000Z",
            "sendingDomain": "example.com",
            "recipientDomain": "gmail.com",
            "accepted": 10,
            "delivered": 8,
            "deferred": 0,
            "hardBounce": 1,
            "softBounce": 0,
            "expired": 0,
            "complained": 0,
            "rejected": 0,
            "suppressed": 0,
        });
        assert_eq!(gmail, &expected);
    }

    async fn statistics_can_be_narrowed(store) {
        let rig = ApiRig::with_counts(store).await;
        let key = rig.acme_key().await;
        let of_domain = key.get(&format!("{STATISTICS}?domain=MAIL.example.com")).await.is_ok();
        assert_eq!(texts_of(items_of(&of_domain["rows"]), "recipientDomain"), ["outlook.com"]);
        let later = format!("{STATISTICS}?from={}&to={}", at(START + HOUR), at(START + 3 * HOUR));
        assert_eq!(key.get(&later).await.is_ok()["rows"], json!([]));
        let by_day = key.get(&format!("{STATISTICS}?granularity=day")).await.is_ok();
        assert_eq!(by_day["granularity"], "day");
        assert!(by_day["rows"].is_array());
    }

    async fn an_unusable_range_is_refused(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.get(&format!("{STATISTICS}?granularity=week&from=never")).await.is_invalid(&["granularity", "from"]);
        let backwards = format!("{STATISTICS}?from={}&to={}", at(START + DAY), at(START));
        key.get(&backwards).await.is_invalid(&["from"]);
        let wide = format!("from={}&to={}", at(START - 90 * DAY), at(START));
        key.get(&format!("{STATISTICS}?{wide}")).await.is_invalid(&["from"]);
        key.get(&format!("{STATISTICS}?granularity=day&{wide}")).await.is_ok();
    }

    async fn too_many_rows_ask_for_a_narrower_range(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:MaxStatsRows", "2")])).await;
        let key = rig.acme_key().await;
        for (domain, is_too_much) in [("one.test", false), ("two.test", false), ("three.test", true)] {
            rig.count(&rig.acme, "example.com", domain, &[(StatCounter::Accepted, 1)]);
            rig.flush().await;
            let answer = key.get(STATISTICS).await;
            if is_too_much { answer.is_invalid(&["from"]) } else { answer.is_ok() };
        }
    }

    async fn recent_events_name_the_domain_and_not_the_recipient(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.sent(json!({ "to": ["x@gmail.test"] })).await;
        rig.deliver_everything(rig.now()).await;
        rig.flush().await;
        let events = key.get(&format!("{RECENT_EVENTS}?limit=10")).await.is_ok();
        let [event] = items_of(&events.json) else {
            panic!("one event is expected: {events:?}");
        };
        assert_eq!((&event["type"], &event["recipientDomain"]), (&json!("delivered"), &json!("gmail.test")));
        assert_eq!((&event["tenantId"], &event["at"]), (&json!(ids::compact(rig.acme.id)), &json!(at(START))));
        assert!(!events.text().contains("x@gmail.test"));

        assert_eq!(rig.key_of(&rig.globex).await.get(RECENT_EVENTS).await.is_ok().json, json!([]));
        key.get(&format!("{RECENT_EVENTS}?limit=0")).await.is_invalid(&["limit"]);
        key.get(&format!("{RECENT_EVENTS}?limit=1001")).await.is_invalid(&["limit"]);
    }

    async fn statistics_need_the_read_scope(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.key_with(&rig.acme, &[Scope::Send]).await;
        key.get(STATISTICS).await.is_problem(ErrorCode::Forbidden);
        key.get(RECENT_EVENTS).await.is_problem(ErrorCode::Forbidden);
    }
}
