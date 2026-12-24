use std::sync::Arc;

use eggmail_server::usage::UsageCounter;
use eggmail_smtp_server::MailGate;
use eggmail_storage::instants::day_number;
use eggmail_storage::records::{DailyUsage, MailFlags, MailFolderRole, UsageLevel, UsageQuery};
use serde_json::json;

use crate::api_mail::letter;
use crate::api_rig::ApiRig;
use crate::stores::{DAY, HOUR, MINUTE, START, TestStore};

const LEASE_NAME: &str = "usage-count";

impl TestStore {
    fn usage_counter_with(&self, mail_gate: MailGate) -> UsageCounter {
        UsageCounter::new(Arc::clone(&self.storage), mail_gate, self.clock.clone(), self.log.clone())
    }

    pub(crate) fn usage_counter(&self) -> UsageCounter {
        self.usage_counter_with(MailGate::default())
    }

    async fn counted_history(&self) -> i64 {
        let usage = self.config.history_usage(None, 0).await.expect("the counts are readable");
        usage.iter().map(|usage| usage.bytes).sum()
    }

    async fn saved_days(&self, level: UsageLevel) -> Vec<DailyUsage> {
        let last_day = day_number(self.now());
        let query = UsageQuery { level, tenant_id: None, first_day: 0, last_day, limit: 1000, cursor: None };
        self.config.daily_usage(&query).await.expect("the saved days are readable").items
    }
}

async fn counted(counter: &UsageCounter) {
    counter.run_once().await.expect("the storage in use is counted");
}

on_both_stores! {
    async fn history_is_counted_every_hour(store) {
        let rig = ApiRig::new(store).await;
        let (key, counter) = (rig.acme_key().await, rig.usage_counter());
        key.sent(json!({})).await;
        counted(&counter).await;
        let first = rig.counted_history().await;
        assert!(first > 0);

        key.sent(json!({})).await;
        rig.pass(59 * MINUTE);
        counted(&counter).await;
        assert_eq!(rig.counted_history().await, first);
        rig.pass(MINUTE);
        counted(&counter).await;
        assert_eq!(rig.counted_history().await, 2 * first);
    }

    async fn the_totals_of_a_day_are_saved_when_it_is_over(store) {
        let rig = ApiRig::new(store).await;
        let counter = rig.usage_counter();
        let anna = rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        let add = async |subject: &str| {
            rig.add_mail(&anna, MailFolderRole::Inbox, MailFlags::NONE, &letter(subject, "text")).await.size
        };
        let first = add("one").await;
        counted(&counter).await;
        assert!(rig.saved_days(UsageLevel::Mailbox).await.is_empty(), "nothing was there the day before");

        rig.pass(DAY);
        counted(&counter).await;
        let both = first + add("two").await;
        rig.pass(HOUR);
        counted(&counter).await;
        rig.pass(DAY);
        counted(&counter).await;
        rig.pass(2 * DAY);
        counted(&counter).await;
        let saved = rig.saved_days(UsageLevel::Mailbox).await;
        let today = day_number(START);
        let expected = [(today, first, 1), (today + 1, both, 2), (today + 3, both, 2)];
        let figures = |usage: &DailyUsage| (usage.day, usage.mailbox_bytes, usage.message_count);
        assert_eq!(saved.iter().map(figures).collect::<Vec<_>>(), expected);
        assert!(saved.iter().all(|usage| usage.mailbox_id == Some(anna.id) && usage.tenant_id == rig.acme.id));

        let domains = rig.saved_days(UsageLevel::Domain).await;
        assert_eq!(domains.len(), 6, "a domain without mail has its row too");
        let of_acme = domains.iter().filter(|usage| usage.domain_id == Some(anna.domain_id));
        assert_eq!(of_acme.map(figures).collect::<Vec<_>>(), expected);
    }

    async fn a_server_started_again_saves_no_day_twice(store) {
        let rig = ApiRig::new(store).await;
        let anna = rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        rig.pass(DAY);
        counted(&rig.usage_counter()).await;
        rig.add_mail(&anna, MailFolderRole::Inbox, MailFlags::NONE, &letter("one", "text")).await;
        rig.pass(HOUR);
        counted(&rig.usage_counter()).await;
        let saved = rig.saved_days(UsageLevel::Mailbox).await;
        assert_eq!(saved.iter().map(|usage| usage.mailbox_bytes).collect::<Vec<_>>(), [0]);
    }

    async fn one_replica_counts_at_a_time(store) {
        let rig = ApiRig::new(store).await;
        let (first, second) = (rig.usage_counter(), rig.usage_counter());
        counted(&first).await;
        rig.acme_key().await.sent(json!({})).await;
        rig.pass(10 * MINUTE);
        counted(&second).await;
        assert_eq!(rig.counted_history().await, 0);
        rig.pass(16 * MINUTE);
        counted(&second).await;
        assert!(rig.counted_history().await > 0);
    }

    async fn nothing_is_counted_while_the_storage_moves(store) {
        let rig = ApiRig::new(store).await;
        rig.acme_key().await.sent(json!({})).await;
        let mail_gate = MailGate::default();
        let counter = rig.usage_counter_with(mail_gate.clone());
        mail_gate.close();
        counted(&counter).await;
        assert!(rig.lease_is_free(LEASE_NAME).await);
        rig.pass(MINUTE);
        mail_gate.open();
        counted(&counter).await;
        assert!(rig.counted_history().await > 0);
    }
}
