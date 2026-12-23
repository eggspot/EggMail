use std::sync::Arc;

use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::mailboxes::RESTORABLE_FOR;
use eggmail_server::mailboxes::purge::MailboxPurge;
use eggmail_storage::instants::day_number;
use eggmail_storage::records::{DomainStatus, InboundActionKind, MailFlags, MailFolderRole, Mailbox, Tenant};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_inbound_messages::draft_for;
use crate::api_mail::letter;
use crate::api_rig::{Answer, ApiRig, Client, items_of, one_with, texts_of};
use crate::stores::{DAY, TestStore};

const USAGE: &str = "/api/v1/usage";
const OF_MAILBOXES: &str = "/api/v1/usage/mailboxes";
const DAILY: &str = "/api/v1/usage/daily";
const OF_TENANTS: &str = "/api/v1/admin/usage";
const DAILY_OF_TENANTS: &str = "/api/v1/admin/usage/daily";

impl ApiRig {
    async fn fill(&self, mailbox: &Mailbox, subjects: &[&str]) -> i64 {
        let mut bytes = 0;
        for subject in subjects {
            let text = letter(subject, "text");
            bytes += self.add_mail(mailbox, MailFolderRole::Inbox, MailFlags::NONE, &text).await.size;
        }

        bytes
    }

    async fn receive_in(&self, tenant: &Tenant) -> i64 {
        let draft = draft_for(&self.domain_of(tenant).await, self.now(), InboundActionKind::Store);
        let bytes = draft.raw.len() as i64;
        self.inbound.accept(vec![draft]).await.expect("the message is accepted");
        bytes
    }

    async fn count_usage(&self) {
        self.usage_counter().run_once().await.expect("the storage in use is counted");
    }

    async fn history_of(&self, tenant: &Tenant) -> i64 {
        let today = day_number(self.now());
        let mut bytes = 0;
        for day in today - 60..=today {
            let stored = self.history.stored_bytes(day).await.expect("the history is readable");
            let of_tenant = stored.iter().filter(|stored| stored.tenant_id == tenant.id);
            bytes += of_tenant.map(|stored| stored.bytes).sum::<i64>();
        }

        bytes
    }

    async fn mail_of_tenant(&self, tenant: &Tenant) -> (i64, i64) {
        let mailboxes = self.config.mailboxes_after(Some(tenant.id), None, Uuid::nil(), 100).await;
        let (mut messages, mut bytes) = (0, 0);
        for mailbox in mailboxes.expect("the mailboxes are readable") {
            for message in self.mail_in(&mailbox, MailFolderRole::Inbox).await {
                messages += 1;
                bytes += message.size;
            }
        }

        (messages, bytes)
    }

    async fn is_what_a_recount_gives(&self, key: &Client, inbound_bytes: i64) -> Answer {
        self.count_usage().await;
        let (messages, mailbox_bytes) = self.mail_of_tenant(&self.acme).await;
        let history_bytes = self.history_of(&self.acme).await;
        let usage = key.get(USAGE).await.is_ok();
        assert_eq!((&usage["messageCount"], &usage["mailboxBytes"]), (&json!(messages), &json!(mailbox_bytes)));
        assert_eq!((&usage["inboundBytes"], &usage["historyBytes"]), (&json!(inbound_bytes), &json!(history_bytes)));
        assert_eq!(usage["totalBytes"], mailbox_bytes + inbound_bytes + history_bytes);
        usage
    }
}

fn numbers_of<'a>(items: &'a [Value], name: &str) -> Vec<&'a Value> {
    items.iter().map(|item| &item[name]).collect()
}

on_both_stores! {
    async fn a_tenant_sees_what_its_mail_takes(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let example = rig.domain_of(&rig.acme).await;
        let shop = rig.add_domain(&rig.acme, "shop.example", DomainStatus::Verified).await;
        let anna = rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        let sales = rig.open_mailbox(&rig.acme, "sales@shop.example", &[]).await;
        let bob = rig.open_mailbox(&rig.globex, "bob@globex.test", &[]).await;
        let (in_anna, in_sales) = (rig.fill(&anna, &["one", "two"]).await, rig.fill(&sales, &["three"]).await);
        rig.fill(&bob, &["four"]).await;
        key.sent(json!({})).await;
        rig.count_usage().await;
        let history = rig.history_of(&rig.acme).await;
        assert!(history > 0);
        let expected = json!({
            "quotaBytes": null,
            "mailboxCount": 2,
            "messageCount": 3,
            "mailboxBytes": in_anna + in_sales,
            "inboundBytes": 0,
            "historyBytes": history,
            "totalBytes": in_anna + in_sales + history,
            "domains": [
                {
                    "domainId": ids::compact(example.id),
                    "domain": "example.com",
                    "mailboxCount": 1,
                    "messageCount": 2,
                    "mailboxBytes": in_anna,
                    "inboundBytes": 0,
                    "historyBytes": history,
                    "totalBytes": in_anna + history,
                },
                {
                    "domainId": ids::compact(shop.id),
                    "domain": "shop.example",
                    "mailboxCount": 1,
                    "messageCount": 1,
                    "mailboxBytes": in_sales,
                    "inboundBytes": 0,
                    "historyBytes": 0,
                    "totalBytes": in_sales,
                },
            ],
        });
        assert_eq!(key.get(USAGE).await.is_ok().json, expected);
    }

    async fn the_figures_are_what_a_recount_gives(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let anna = rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        let ben = rig.open_mailbox(&rig.acme, "ben@example.com", &[]).await;
        rig.fill(&anna, &["one", "two", "three"]).await;
        rig.fill(&ben, &["four"]).await;
        let inbound = rig.receive_in(&rig.acme).await;
        rig.receive_in(&rig.globex).await;
        key.sent(json!({})).await;
        rig.deliver_everything(rig.now()).await;
        let before = rig.is_what_a_recount_gives(&key, inbound).await;

        let deleted = rig.mail_in(&anna, MailFolderRole::Inbox).await.remove(0);
        rig.mail.delete(anna.id, &[deleted.id], rig.now()).await.expect("the message is deleted");
        let after = rig.is_what_a_recount_gives(&key, inbound).await;
        assert_eq!((&before["messageCount"], &after["messageCount"]), (&json!(4), &json!(3)));

        rig.config.delete_mailbox(anna.id, rig.now()).await.expect("the mailbox is deleted");
        let kept = rig.is_what_a_recount_gives(&key, inbound).await;
        assert_eq!(kept["mailboxCount"], 2, "the mail of a deleted mailbox is kept for a while");

        rig.pass(RESTORABLE_FOR);
        rig.maintenance.run(rig.now()).await.expect("the maintenance runs");
        let purge = MailboxPurge::new(Arc::clone(&rig.storage), rig.clock.clone(), rig.log.clone());
        assert_eq!(purge.run_once().await.expect("the purge runs"), 1);
        let left = rig.is_what_a_recount_gives(&key, 0).await;
        assert_eq!((&left["mailboxCount"], &left["messageCount"]), (&json!(1), &json!(1)));
        assert_eq!(left["historyBytes"], 0);
    }

    async fn each_mailbox_is_listed_with_its_size(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let anna = rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        let ben = rig.open_mailbox(&rig.acme, "ben@example.com", &[]).await;
        rig.change_mailbox(&ben, |ben| ben.quota_bytes = Some(5000)).await;
        rig.open_mailbox(&rig.globex, "bob@globex.test", &[]).await;
        let used = rig.fill(&anna, &["one"]).await;
        let first = key.get(&format!("{OF_MAILBOXES}?limit=1")).await.is_ok();
        let second = key.get(&format!("{OF_MAILBOXES}?limit=1&cursor={}", first.string("next_cursor"))).await.is_ok();
        assert_eq!(second["next_cursor"], Value::Null);
        let listed = [first.items(), second.items()].concat();
        let expected = json!({
            "mailboxId": ids::compact(anna.id),
            "externalId": null,
            "domainId": ids::compact(anna.domain_id),
            "address": "anna@example.com",
            "status": "active",
            "quotaBytes": 10_i64 << 30,
            "usedBytes": used,
            "messageCount": 1,
        });
        assert_eq!(*one_with(&json!(listed), "address", "anna@example.com"), expected);
        assert_eq!(one_with(&json!(listed), "address", "ben@example.com")["quotaBytes"], 5000);

        let elsewhere = ids::compact(rig.domain_of(&rig.globex).await.id);
        assert!(key.get(&format!("{OF_MAILBOXES}?domainId={elsewhere}")).await.is_ok().items().is_empty());
        key.get(&format!("{OF_MAILBOXES}?cursor=x&domainId=y")).await.is_invalid(&["cursor", "domainId"]);
    }

    async fn a_platform_sees_every_tenant(store) {
        let rig = ApiRig::new(store).await;
        let platform = rig.admin_key_with(&["usage"]).await;
        let shop = Tenant { external_id: Some("shop-7".to_owned()), ..rig.acme.clone() };
        rig.limit_tenant(&shop, 5000).await;
        let anna = rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        let used = rig.fill(&anna, &["one", "two"]).await;
        let inbound = rig.receive_in(&rig.globex).await;
        let answer = platform.get(OF_TENANTS).await.is_ok();
        let expected = json!({
            "tenantId": ids::compact(rig.acme.id),
            "externalId": "shop-7",
            "name": "Acme Corp",
            "quotaBytes": 5000,
            "mailboxCount": 1,
            "messageCount": 2,
            "mailboxBytes": used,
            "inboundBytes": 0,
            "historyBytes": 0,
            "totalBytes": used,
        });
        let items = json!(answer.items());
        assert_eq!(*one_with(&items, "name", "Acme Corp"), expected);
        let globex = one_with(&items, "name", "Globex");
        assert_eq!((&globex["inboundBytes"], &globex["mailboxCount"]), (&json!(inbound), &json!(0)));
        assert_eq!((answer.items().len(), &answer["next_cursor"]), (2, &Value::Null));

        let first = platform.get(&format!("{OF_TENANTS}?limit=1")).await.is_ok();
        let second = format!("{OF_TENANTS}?limit=1&cursor={}", first.string("next_cursor"));
        let second = platform.get(&second).await.is_ok();
        assert_ne!(first.items()[0]["tenantId"], second.items()[0]["tenantId"]);
        assert_eq!(second["next_cursor"], Value::Null);
        platform.get("/api/v1/admin/tenants").await.is_problem(ErrorCode::Forbidden);
    }

    async fn past_days_are_shown_by_tenant_domain_or_mailbox(store) {
        let rig = ApiRig::new(store).await;
        let (key, platform) = (rig.acme_key().await, rig.admin_key_with(&["usage"]).await);
        let anna = rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        rig.change_mailbox(&anna, |anna| anna.external_id = Some("person-7".to_owned())).await;
        let used = rig.fill(&anna, &["one"]).await;
        rig.pass(DAY);
        rig.count_usage().await;
        rig.pass(DAY);
        rig.count_usage().await;

        let by_mailbox = key.get(&format!("{DAILY}?by=mailbox")).await.is_ok();
        let expected = json!({
            "day": "2026-10-12",
            "tenantId": ids::compact(rig.acme.id),
            "tenantExternalId": null,
            "domainId": ids::compact(anna.domain_id),
            "domain": "example.com",
            "mailboxId": ids::compact(anna.id),
            "mailboxExternalId": "person-7",
            "mailboxCount": 1,
            "messageCount": 1,
            "mailboxBytes": used,
            "inboundBytes": 0,
            "historyBytes": 0,
            "totalBytes": used,
        });
        assert_eq!(by_mailbox.items()[0], expected);
        assert_eq!(texts_of(by_mailbox.items(), "day"), ["2026-10-12", "2026-10-13"]);
        let by_domain = key.get(DAILY).await.is_ok();
        assert_eq!(texts_of(by_domain.items(), "domain"), ["example.com", "example.com"]);
        assert_eq!(by_domain.items()[0]["mailboxId"], Value::Null);
        let one_day = key.get(&format!("{DAILY}?by=tenant&from=2026-10-13&to=2026-10-13")).await.is_ok();
        assert_eq!(numbers_of(one_day.items(), "mailboxBytes"), [&json!(used)]);
        assert_eq!(one_day.items()[0]["domainId"], Value::Null);

        let all = platform.get(&format!("{DAILY_OF_TENANTS}?limit=3")).await.is_ok();
        let rest = format!("{DAILY_OF_TENANTS}?limit=3&cursor={}", all.string("next_cursor"));
        assert_eq!((all.items().len(), platform.get(&rest).await.is_ok().items().len()), (3, 1));
        let of_globex = format!("{DAILY_OF_TENANTS}?tenantId={}", ids::compact(rig.globex.id));
        let of_globex = platform.get(&of_globex).await.is_ok();
        assert_eq!(numbers_of(items_of(&of_globex["items"]), "mailboxBytes"), [&json!(0), &json!(0)]);
    }

    async fn a_question_about_past_days_must_make_sense(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for (query, field) in [
            ("by=user", "by"),
            ("from=yesterday", "from"),
            ("to=1999-12-31", "to"),
            ("from=2026-10-12T00:00:00Z", "from"),
            ("from=2026-10-13&to=2026-10-12", "from"),
            ("limit=1001", "limit"),
            ("cursor=x", "cursor"),
        ] {
            key.get(&format!("{DAILY}?{query}")).await.is_invalid(&[field]);
        }

        let platform = rig.admin_key_with(&["usage"]).await;
        platform.get(&format!("{DAILY_OF_TENANTS}?tenantId=x")).await.is_invalid(&["tenantId"]);
    }
}
