use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{DashboardRole, DomainStatus, Mailbox, MailboxPermission, Tenant};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_rig::{Answer, ApiRig, Client, items_of, texts_of, with_settings};
use crate::stores::{DAY, SECOND, together};

pub(crate) const MAILBOXES: &str = "/api/v1/mailboxes";
const GIBIBYTE: i64 = 1 << 30;

fn path_of(mailbox: &Answer) -> String {
    format!("{MAILBOXES}/{}", mailbox.id())
}

fn member_path(mailbox: &str, user_id: &str) -> String {
    format!("{mailbox}/members/{user_id}")
}

impl Client {
    pub(crate) async fn create_mailbox(&self, address: &str) -> Answer {
        self.post(MAILBOXES, json!({ "address": address })).await
    }

    async fn addresses(&self, query: &str) -> Vec<String> {
        let list = self.get(&format!("{MAILBOXES}{query}")).await.is_ok();
        texts_of(items_of(&list["items"]), "address").into_iter().map(str::to_owned).collect()
    }
}

#[expect(clippy::wrong_self_convention, reason = "the answer is checked and handed on")]
impl Answer {
    #[track_caller]
    fn is_conflict_with(self, reason: &str, owner: &Self) {
        let answer = self.is_problem(ErrorCode::Conflict);
        assert_eq!((answer.string("reason"), answer.string("id")), (reason, owner.id().as_str()));
    }

    #[track_caller]
    fn is_conflict_because(self, reason: &str) {
        assert_eq!(self.is_problem(ErrorCode::Conflict).string("reason"), reason);
    }
}

impl ApiRig {
    pub(crate) async fn mailbox_named(&self, address: &str) -> Mailbox {
        let mailbox = self.config.mailbox_by_address(address).await.expect("the mailboxes are readable");
        mailbox.unwrap_or_else(|| panic!("{address} belongs to a mailbox"))
    }

    async fn add_member_of(&self, tenant: &Tenant, name: &str) -> String {
        ids::compact(self.add_user(name, DashboardRole::Member, Some(tenant)).await.id)
    }

    async fn is_marked_as_changed(&self, work: impl Future<Output = Answer>) -> bool {
        let api = &self.server.api;
        let before = (api.inbound_changes.version(), api.verification.registrar().changes.version());
        work.await;
        let after = (api.inbound_changes.version(), api.verification.registrar().changes.version());
        after.0 > before.0 && after.1 > before.1
    }
}

on_both_stores! {
    async fn a_mailbox_is_created_with_aliases_and_members(store) {
        let rig = ApiRig::new(store).await;
        let anna = rig.add_member_of(&rig.acme, "anna").await;
        let alice = ids::compact(rig.user("alice").await.id);
        let key = rig.admin_key_with(&["mailboxes"]).await.acting_for(rig.acme.id);
        let body = json!({
            "address": " Sales@Example.COM ",
            "displayName": " Sales team ",
            "aliases": ["hello@example.com", "HELLO@example.com", "sales@example.com"],
            "quotaBytes": 50 * GIBIBYTE,
            "dailySendLimit": 900,
            "externalId": "box-1",
            "members": [
                { "userId": anna, "permission": "send" },
                { "userId": alice, "permission": "manage" },
            ],
        });
        let created = key.post(MAILBOXES, body).await.is_created();
        assert_eq!(created.header("Location"), Some(path_of(&created).as_str()));
        let expected = json!({
            "id": created.id(),
            "domainId": ids::compact(rig.domain_of(&rig.acme).await.id),
            "address": "sales@example.com",
            "displayName": "Sales team",
            "status": "active",
            "quotaBytes": 50 * GIBIBYTE,
            "dailySendLimit": 900,
            "externalId": "box-1",
            "createdAt": "2026-10-12T12:30:00.000Z",
            "deletedAt": null,
            "aliases": ["hello@example.com"],
            "members": created["members"],
        });
        assert_eq!(created.json, expected);
        let mut members = items_of(&created["members"]).to_vec();
        members.sort_by_key(|member| member["userName"].to_string());
        assert_eq!(members, [
            json!({ "userId": alice, "userName": "alice", "externalId": null, "permission": "manage" }),
            json!({ "userId": anna, "userName": "anna", "externalId": null, "permission": "send" }),
        ]);
        assert_eq!(key.get(&path_of(&created)).await.is_ok().json, created.json);
        let line = format!("Information api: Mailbox created: actor admin key platform, mailbox {}", created.id());
        assert!(rig.logged().iter().any(|logged| logged.starts_with(&line)), "{:?}", rig.logged());
    }

    async fn an_invalid_new_mailbox_names_the_field(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let bob = ids::compact(rig.user("bob").await.id);
        let own = ids::compact(rig.user("alice").await.id);
        for address in [
            "",
            "anna",
            "@example.com",
            ".anna@example.com",
            "anna.@example.com",
            "an..na@example.com",
            "anna+tag@example.com",
            "änna@example.com",
            "an na@example.com",
            "anna@elsewhere.example",
            "anna@globex.test",
            "anna@localhost",
            &format!("{}@example.com", "a".repeat(65)),
        ] {
            alice.create_mailbox(address).await.is_invalid(&["address"]);
        }

        let member = |user_id: &str, permission: &str| json!({ "userId": user_id, "permission": permission });
        for (members, field) in [
            (json!({ "aliases": ["ok@example.com", "bad"] }), "aliases[1]"),
            (json!({ "aliases": vec!["a@example.com"; 51] }), "aliases"),
            (json!({ "displayName": "a\u{7}" }), "displayName"),
            (json!({ "quotaBytes": 1 }), "quotaBytes"),
            (json!({ "dailySendLimit": -1 }), "dailySendLimit"),
            (json!({ "externalId": " x" }), "externalId"),
            (json!({ "members": [member(&bob, "read")] }), "members[0].userId"),
            (json!({ "members": [member(&own, "read"), member(&own, "send")] }), "members[1].userId"),
            (json!({ "members": [member(&own, "own")] }), "members[0].permission"),
            (json!({ "owner": own }), "owner"),
        ] {
            let mut body = json!({ "address": "anna@example.com" });
            body.as_object_mut().expect("an object").extend(members.as_object().expect("an object").clone());
            alice.post(MAILBOXES, body).await.is_invalid(&[field]);
        }

        assert!(alice.addresses("").await.is_empty());
    }

    async fn a_tenant_cannot_raise_its_own_limits(store) {
        let rig = ApiRig::new(store).await;
        let (alice, root) = (rig.signed_in("alice").await, rig.admin_of(&rig.acme).await);
        let mailbox = path_of(&alice.create_mailbox("anna@example.com").await.is_created());
        for (limits, field) in [
            (json!({ "quotaBytes": 10 * GIBIBYTE + 1 }), "quotaBytes"),
            (json!({ "dailySendLimit": 501 }), "dailySendLimit"),
        ] {
            alice.patch(&mailbox, limits.clone()).await.is_invalid(&[field]);
            assert_eq!(root.patch(&mailbox, limits.clone()).await.is_ok()[field], limits[field]);
        }

        let smaller = json!({ "quotaBytes": GIBIBYTE, "dailySendLimit": 0 });
        let changed = alice.patch(&mailbox, smaller).await.is_ok();
        assert_eq!((&changed["quotaBytes"], &changed["dailySendLimit"]), (&json!(GIBIBYTE), &json!(0)));
        let reset = alice.patch(&mailbox, json!({ "quotaBytes": null, "dailySendLimit": null })).await.is_ok();
        assert!(reset["quotaBytes"].is_null() && reset["dailySendLimit"].is_null());
    }

    async fn a_change_touches_only_what_it_names(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let body = json!({ "address": "anna@example.com", "displayName": "Anna", "externalId": "1" });
        let created = alice.post(MAILBOXES, body).await.is_created();
        let path = path_of(&created);
        assert_eq!(alice.patch(&path, json!({})).await.is_ok().json, created.json);
        let suspended = alice.patch(&path, json!({ "status": "suspended" })).await.is_ok();
        assert_eq!((suspended.string("status"), suspended.string("displayName")), ("suspended", "Anna"));
        let cleared = alice.patch(&path, json!({ "displayName": null, "externalId": null })).await.is_ok();
        assert_eq!((cleared.string("displayName"), &cleared["externalId"]), ("", &Value::Null));
        assert_eq!(cleared.string("status"), "suspended");
        for status in ["deleted", "gone"] {
            alice.patch(&path, json!({ "status": status })).await.is_invalid(&["status"]);
        }

        alice.patch(&path, json!({ "address": "other@example.com" })).await.is_invalid(&["address"]);
    }

    async fn an_address_belongs_to_one_mailbox(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let with_alias = json!({ "address": "anna@example.com", "aliases": ["hello@example.com"] });
        let anna = alice.post(MAILBOXES, with_alias).await.is_created();
        for taken in ["anna@example.com", "hello@example.com"] {
            alice.create_mailbox(taken).await.is_conflict_with("address_taken", &anna);
        }

        let ben = alice.create_mailbox("ben@example.com").await.is_created();
        let aliases = format!("{}/aliases", path_of(&ben));
        alice.post(&aliases, json!({ "address": "Hello@example.com" })).await.is_conflict_with("address_taken", &anna);
        let own = alice.post(&aliases, json!({ "address": "ben@example.com" })).await.is_ok();
        assert_eq!(own["aliases"], json!([]));
        let added = alice.post(&aliases, json!({ "address": "Benny@example.com" })).await.is_ok();
        assert_eq!(added["aliases"], json!(["benny@example.com"]));
        alice.post(&aliases, json!({ "address": "ben@globex.test" })).await.is_invalid(&["address"]);

        for (alias, is_removed) in [("BENNY%40example.com", true), ("benny%40example.com", false)] {
            let answer = alice.delete(&format!("{aliases}/{alias}")).await;
            if is_removed { answer.has_no_content() } else { answer.is_problem(ErrorCode::NotFound) };
        }

        alice.delete(&format!("{aliases}/ben%40example.com")).await.is_problem(ErrorCode::NotFound);
        alice.create_mailbox("benny@example.com").await.is_created();
    }

    async fn an_external_id_belongs_to_one_mailbox_of_a_tenant(store) {
        let rig = ApiRig::new(store).await;
        let (alice, bob) = (rig.signed_in("alice").await, rig.signed_in("bob").await);
        let with_id = |address: &str| json!({ "address": address, "externalId": "1" });
        let anna = alice.post(MAILBOXES, with_id("anna@example.com")).await.is_created();
        alice.post(MAILBOXES, with_id("ben@example.com")).await.is_conflict_with("external_id_exists", &anna);
        bob.post(MAILBOXES, with_id("bob@globex.test")).await.is_created();
        let ben = path_of(&alice.create_mailbox("ben@example.com").await.is_created());
        alice.patch(&ben, json!({ "externalId": "1" })).await.is_conflict_with("external_id_exists", &anna);
        assert_eq!(alice.addresses("?externalId=1").await, ["anna@example.com"]);
        assert!(alice.addresses("?externalId=2").await.is_empty());
    }

    async fn members_are_users_of_the_tenant(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let anna = rig.add_member_of(&rig.acme, "anna").await;
        let mailbox = path_of(&alice.create_mailbox("sales@example.com").await.is_created());
        let member = member_path(&mailbox, &anna);
        for permission in ["read", "manage"] {
            let answer = alice.put(&member, json!({ "permission": permission })).await.is_ok();
            assert_eq!((answer.string("userName"), answer.string("permission")), ("anna", permission));
        }

        let stored = rig.config.mailbox_permission(rig.mailbox_named("sales@example.com").await.id, id_of(&anna));
        assert_eq!(stored.await.expect("the members are readable"), Some(MailboxPermission::Manage));
        assert_eq!(alice.addresses(&format!("?userId={anna}")).await, ["sales@example.com"]);
        alice.put(&member, json!({ "permission": "own" })).await.is_invalid(&["permission"]);
        for outsider in ["bob", "root"] {
            let outsider = ids::compact(rig.user(outsider).await.id);
            let path = member_path(&mailbox, &outsider);
            alice.put(&path, json!({ "permission": "read" })).await.is_problem(ErrorCode::NotFound);
            assert!(alice.addresses(&format!("?userId={outsider}")).await.is_empty());
        }

        alice.delete(&member).await.has_no_content();
        alice.delete(&member).await.is_problem(ErrorCode::NotFound);
        assert_eq!(alice.get(&mailbox).await.is_ok()["members"], json!([]));
    }

    async fn a_deleted_mailbox_keeps_its_address_and_can_be_restored_for_30_days(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let anna = alice.create_mailbox("anna@example.com").await.is_created();
        let path = path_of(&anna);
        for _ in 0..2 {
            alice.delete(&path).await.has_no_content();
        }

        let deleted = alice.get(&path).await.is_ok();
        assert_eq!((deleted.string("status"), deleted["deletedAt"].is_string()), ("deleted", true));
        assert!(alice.addresses("").await.is_empty());
        assert_eq!(alice.addresses("?status=deleted").await, ["anna@example.com"]);
        alice.create_mailbox("anna@example.com").await.is_conflict_with("address_reserved", &anna);
        alice.patch(&path, json!({ "displayName": "x" })).await.is_conflict_because("mailbox_deleted");
        let aliases = format!("{path}/aliases");
        alice.post(&aliases, json!({ "address": "b@example.com" })).await.is_conflict_because("mailbox_deleted");

        rig.clock.advance(30 * DAY - SECOND);
        let alice = rig.signed_in("alice").await;
        for _ in 0..2 {
            let restored = alice.post_nothing(&format!("{path}/restore")).await.is_ok();
            assert_eq!((restored.string("status"), &restored["deletedAt"]), ("active", &Value::Null));
        }

        alice.delete(&path).await.has_no_content();
        rig.clock.advance(30 * DAY);
        let alice = rig.signed_in("alice").await;
        alice.post_nothing(&format!("{path}/restore")).await.is_conflict_because("mailbox_expired");
    }

    async fn the_number_of_mailboxes_is_limited(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:MaxMailboxesPerTenant", "2")])).await;
        let alice = rig.signed_in("alice").await;
        let first = path_of(&alice.create_mailbox("one@example.com").await.is_created());
        alice.create_mailbox("two@example.com").await.is_created();
        alice.create_mailbox("three@example.com").await.is_conflict_because("too_many_mailboxes");
        alice.delete(&first).await.has_no_content();
        alice.create_mailbox("three@example.com").await.is_created();
        alice.post_nothing(&format!("{first}/restore")).await.is_conflict_because("too_many_mailboxes");
        rig.signed_in("bob").await.create_mailbox("one@globex.test").await.is_created();
    }

    async fn mailboxes_are_listed_by_address_in_pages(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let second = rig.add_domain(&rig.acme, "example.net", DomainStatus::Pending).await;
        for address in ["c@example.com", "a@example.com", "b@example.net"] {
            alice.create_mailbox(address).await.is_created();
        }

        let (mut found, mut cursor) = (Vec::new(), String::new());
        loop {
            let page = alice.get(&format!("{MAILBOXES}?limit=1&cursor={cursor}")).await.is_ok();
            found.extend(texts_of(items_of(&page["items"]), "address").into_iter().map(str::to_owned));
            assert!(page["items"][0]["members"].is_null());
            let Some(next) = page["next_cursor"].as_str() else {
                break;
            };
            next.clone_into(&mut cursor);
        }

        assert_eq!(found, ["a@example.com", "b@example.net", "c@example.com"]);
        let of_domain = format!("?domainId={}", ids::compact(second.id));
        assert_eq!(alice.addresses(&of_domain).await, ["b@example.net"]);
        for (query, field) in
            [("cursor=garbage", "cursor"), ("status=gone", "status"), ("limit=0", "limit"), ("domainId=x", "domainId")]
        {
            alice.get(&format!("{MAILBOXES}?{query}")).await.is_invalid(&[field]);
        }
    }

    async fn requests_that_arrive_together_make_one_mailbox(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let answers = together((0..6).map(|_| alice.create_mailbox("anna@example.com"))).await;
        let (created, refused): (Vec<_>, Vec<_>) =
            answers.into_iter().partition(|answer| answer.status == http::StatusCode::CREATED);
        assert_eq!(created.len(), 1);
        for answer in refused {
            answer.is_conflict_with("address_taken", &created[0]);
        }
    }

    async fn every_change_is_passed_on_to_the_mail_server(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        assert!(rig.is_marked_as_changed(alice.create_mailbox("anna@example.com")).await);
        let path = format!("{MAILBOXES}/{}", ids::compact(rig.mailbox_named("anna@example.com").await.id));
        assert!(rig.is_marked_as_changed(alice.patch(&path, json!({ "status": "suspended" }))).await);
        assert!(rig.is_marked_as_changed(alice.delete(&path)).await);
        assert!(!rig.is_marked_as_changed(alice.get(&path)).await);
    }
}

fn id_of(text: &str) -> Uuid {
    text.parse().expect("an id")
}
