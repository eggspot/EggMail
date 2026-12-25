use std::sync::Arc;

use eggmail_core::ids;
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::company_upkeep::CompanyUpkeep;
use eggmail_server::mailboxes::purge::MailboxPurge;
use eggmail_storage::records::{MailFlags, MailFolderRole, MailboxStatus};
use serde_json::{Value, json};

use crate::api_mail::{MailRig, has_reason, letter};
use crate::api_rig::{Answer, Client, one_with, texts_of};
use crate::stores::{DAY, SECOND, TestStore, only};

const AUDIT: &str = "/api/v1/audit";
const HOLDS: &str = "/api/v1/holds";
const MESSAGES: &str = "/api/v1/compliance/messages";
const POLICY: &str = "/api/v1/policy";

impl TestStore {
    pub(crate) async fn upkeep(&self) {
        let upkeep = CompanyUpkeep::new(Arc::clone(&self.storage), self.clock.clone(), self.log.clone());
        upkeep.run_once(true).await.expect("the pass runs");
    }
}

impl MailRig {
    async fn administrator(&self) -> Client {
        self.signed_in("alice").await
    }

    async fn delete_for_good(&self, message: &str) {
        let trash = self.folder(MailFolderRole::Trash).await;
        let moved = json!({ "messageIds": [message], "moveToFolderId": trash });
        self.post("/messages/update", moved).await.is_ok();
        let deleted = self.post("/messages/delete", json!({ "messageIds": [message] })).await.is_ok();
        assert_eq!(deleted["deleted"], json!(1));
    }
}

fn subjects(answer: &Answer) -> Vec<&str> {
    texts_of(answer.items(), "subject")
}

on_both_stores! {
    async fn changes_are_in_the_audit_log_without_secrets(store) {
        let rig = MailRig::new(store).await;
        let alice = rig.administrator().await;
        let person = json!({ "userName": "ben", "password": "a very secret password" });
        let ben = alice.post("/api/v1/people", person).await.is_created().id();
        rig.pass(SECOND);
        alice.delete(&format!("/api/v1/people/{ben}")).await.has_no_content();
        rig.pass(SECOND);
        alice.post("/api/v1/people", json!({ "userName": "" })).await.is_problem(ErrorCode::ValidationFailed);
        alice.get("/api/v1/people").await.is_ok();

        let log = alice.get(AUDIT).await.is_ok();
        assert_eq!(texts_of(log.items(), "action"), ["people.remove", "people.add"], "newest first, only what was done");
        let added = one_with(&log["items"], "action", "people.add");
        assert_eq!((&added["actor"], &added["actorKind"]), (&json!("alice"), &json!("person")));
        assert_eq!((&added["object"], &added["objectKind"], &added["objectId"]), (&json!("ben"), &json!("person"), &json!(ben)));
        assert_eq!(added["address"], json!("127.0.0.1"));
        assert!(!log.text().contains("a very secret password"), "{log:?}");

        let removals = alice.get(&format!("{AUDIT}?action=people.remove&actor=alice")).await.is_ok();
        assert_eq!(removals.items().len(), 1);
        let first = alice.get(&format!("{AUDIT}?limit=1")).await.is_ok();
        let next = alice.get(&format!("{AUDIT}?limit=1&cursor={}", first.string("next_cursor"))).await.is_ok();
        assert_eq!(texts_of(next.items(), "action"), ["people.add"]);
        let csv = alice.get(&format!("{AUDIT}/export")).await.is_ok();
        assert!(csv.text().contains("people.add") && csv.text().contains("people.remove"), "{}", csv.text());

        assert!(rig.signed_in("bob").await.get(AUDIT).await.is_ok().items().is_empty());
        let people = rig.key_with(&rig.acme, &[Scope::People]).await;
        people.get(AUDIT).await.is_problem(ErrorCode::Forbidden);
    }

    async fn a_hold_keeps_what_the_owner_deletes(store) {
        let rig = MailRig::new(store).await;
        let alice = rig.administrator().await;
        let kept = rig.received(&letter("Contract", "the secret price")).await;
        let hold = alice.post(HOLDS, json!({ "name": "Case 7" })).await.is_created();
        assert_eq!((&hold["mailboxIds"], &hold["releasedAt"]), (&json!([]), &Value::Null));
        rig.delete_for_good(&ids::compact(kept.id)).await;
        rig.get(&format!("/messages/{}", ids::compact(kept.id))).await.is_problem(ErrorCode::NotFound);

        let found = alice.get(&format!("{MESSAGES}?text=contract")).await.is_ok();
        let message = &found.items()[0];
        assert_eq!((&message["subject"], &message["wasDeleted"]), (&json!("Contract"), &json!(true)));
        let raw = format!("{MESSAGES}/{}/{}/raw", ids::compact(rig.mailbox.id), message["id"].as_str().expect("an id"));
        assert!(alice.get(&raw).await.is_ok().text().contains("the secret price"));
        let mbox = alice.get(&format!("{MESSAGES}/export?text=contract")).await.is_ok();
        assert!(mbox.text().starts_with("From ") && mbox.text().contains("the secret price"));
        let log = alice.get(AUDIT).await.is_ok();
        assert!(log.text().contains("contract"), "the words are in the log: {log:?}");

        alice.delete(&format!("{HOLDS}/{}", hold.id())).await.has_no_content();
        rig.upkeep().await;
        assert!(alice.get(&format!("{MESSAGES}?text=contract")).await.is_ok().items().is_empty());
        assert_ne!(only(alice.get(HOLDS).await.is_ok().items().to_vec())["releasedAt"], Value::Null);
    }

    async fn a_held_mailbox_outlives_its_deletion(store) {
        let rig = MailRig::new(store).await;
        let alice = rig.administrator().await;
        rig.received(&letter("Contract", "signed")).await;
        let mailbox = ids::compact(rig.mailbox.id);
        let hold = alice.post(HOLDS, json!({ "name": "Case 7", "mailboxIds": [mailbox] })).await.is_created().id();
        rig.upkeep().await;
        alice.delete(&format!("/api/v1/mailboxes/{mailbox}")).await.has_no_content();
        rig.pass(40 * DAY);
        let purge = MailboxPurge::new(Arc::clone(&rig.storage), rig.clock.clone(), rig.log.clone());
        purge.run_once().await.expect("the pass runs");
        let kept = rig.config.mailbox(rig.mailbox.id).await.expect("the mailboxes are readable");
        assert_eq!(kept.map(|mailbox| mailbox.status), Some(MailboxStatus::Deleted));
        assert_eq!(rig.administrator().await.get(&format!("{MESSAGES}?text=signed")).await.is_ok().items().len(), 1);

        rig.administrator().await.delete(&format!("{HOLDS}/{hold}")).await.has_no_content();
        rig.upkeep().await;
        purge.run_once().await.expect("the pass runs");
        assert!(rig.config.mailbox(rig.mailbox.id).await.expect("the mailboxes are readable").is_none());
    }

    async fn old_mail_goes_after_the_days_of_the_company(store) {
        let rig = MailRig::new(store).await;
        rig.received(&letter("Old", "old")).await;
        rig.add_mail(&rig.mailbox, MailFolderRole::Trash, MailFlags::NONE, &letter("Old trash", "old")).await;
        rig.pass(40 * DAY);
        rig.received(&letter("New", "new")).await;
        rig.upkeep().await;
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 2, "nothing is deleted unless the company asks");

        let alice = rig.administrator().await;
        alice.patch(POLICY, json!({ "keepsDiscardedDays": 30 })).await.is_ok();
        rig.upkeep().await;
        let left = (rig.mail(MailFolderRole::Inbox).await.len(), rig.mail(MailFolderRole::Trash).await.len());
        assert_eq!(left, (2, 0));
        alice.patch(POLICY, json!({ "keepsMailDays": 30 })).await.is_ok();
        rig.upkeep().await;
        assert_eq!(only(rig.mail(MailFolderRole::Inbox).await).subject.as_deref(), Some("New"));
    }

    async fn the_search_covers_the_company_and_nothing_else(store) {
        let rig = MailRig::new(store).await;
        let ben = rig.open_mailbox(&rig.acme, "ben@example.com", &[]).await;
        let carl = rig.open_mailbox(&rig.globex, "carl@globex.test", &[]).await;
        rig.received(&letter("Budget one", "numbers")).await;
        for mailbox in [&ben, &carl] {
            rig.add_mail(mailbox, MailFolderRole::Inbox, MailFlags::NONE, &letter("Budget two", "numbers")).await;
        }
        let alice = rig.administrator().await;
        let mut found = Vec::new();
        let mut path = format!("{MESSAGES}?text=budget&limit=1");
        loop {
            let page = alice.get(&path).await.is_ok();
            found.extend(page.items().iter().map(|item| item["mailbox"].as_str().expect("an address").to_owned()));
            match page["next_cursor"].as_str() {
                Some(cursor) => path = format!("{MESSAGES}?text=budget&limit=1&cursor={cursor}"),
                None => break,
            }
        }
        found.sort_unstable();
        assert_eq!(found, ["anna@example.com", "ben@example.com"]);
        let of_ben = alice.get(&format!("{MESSAGES}?text=budget&mailboxId={}", ids::compact(ben.id))).await.is_ok();
        assert_eq!(subjects(&of_ben), ["Budget two"]);
        let foreign = format!("{MESSAGES}?text=budget&mailboxId={}", ids::compact(carl.id));
        assert!(alice.get(&foreign).await.status.is_client_error());

        rig.anna.get(MESSAGES).await.is_problem(ErrorCode::Forbidden);
        let operators = [
            rig.admin_of(&rig.acme).await,
            rig.admin_key_with(&["compliance"]).await.acting_for(rig.acme.id),
        ];
        for operator in operators {
            operator.get(HOLDS).await.is_ok();
            has_reason(operator.get(MESSAGES).await, ErrorCode::Forbidden, "company_only");
        }
        rig.key_with(&rig.acme, &[Scope::Mailboxes, Scope::Read]).await.get(MESSAGES).await
            .is_problem(ErrorCode::Forbidden);
    }
}
