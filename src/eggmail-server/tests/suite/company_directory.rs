use bytes::Bytes;
use eggmail_server::api::authentication::Scope;
use eggmail_storage::records::{DashboardRole, MailboxPermission};
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, items_of, one_with, texts_of};
use crate::stores::{TestStore, only};

const USERS: &str = "/scim/v2/Users";
const GROUPS: &str = "/scim/v2/Groups";
const PATCH: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";

struct Directory {
    rig: ApiRig,
    client: Client,
}

impl Directory {
    async fn new(store: TestStore) -> Self {
        let rig = ApiRig::new(store).await;
        let client = rig.key_with(&rig.acme, &[Scope::People]).await;
        Self { rig, client }
    }

    async fn sent(&self, method: Method, path: &str, body: Value) -> Answer {
        let body = Bytes::from(body.to_string());
        let answer = self.client.send(method, path, Some("application/scim+json"), body).await;
        let is_scim = answer.header("Content-Type").is_some_and(|kind| kind.starts_with("application/scim+json"));
        assert!(is_scim, "{answer:?}");
        answer
    }

    async fn add_user(&self, name: &str, external_id: &str) -> Answer {
        let user = json!({
            "schemas": ["urn:ietf:params:scim:schemas:core:2.0:User"],
            "userName": name,
            "externalId": external_id,
            "name": { "givenName": "Anna", "familyName": "Lee" },
            "active": true,
        });
        self.sent(Method::POST, USERS, user).await.is_created()
    }

    async fn patch(&self, path: &str, operations: Value) -> Answer {
        self.sent(Method::PATCH, path, json!({ "schemas": [PATCH], "Operations": operations })).await
    }
}

fn found(answer: &Answer) -> &[Value] {
    assert_eq!(answer["totalResults"], json!(items_of(&answer["Resources"]).len()));
    items_of(&answer["Resources"])
}

on_both_stores! {
    async fn a_person_added_by_the_directory_gets_a_mailbox(store) {
        let directory = Directory::new(store).await;
        let made = directory.add_user("Anna@Example.com", "7").await;
        assert_eq!((made.string("userName"), made.string("displayName")), ("anna@example.com", "Anna Lee"));
        assert_eq!((&made["active"], &made["externalId"]), (&json!(true), &json!("7")));
        assert_eq!(made["emails"][0]["value"], json!("anna@example.com"));
        let rig = &directory.rig;
        let anna = rig.user("anna@example.com").await;
        assert_eq!(anna.role, DashboardRole::Member);
        let mailbox = rig.mailbox_named("anna@example.com").await;
        let member = only(rig.config.mailbox_members(mailbox.id).await.expect("the members are readable"));
        assert_eq!((member.user_id, member.permission), (anna.id, MailboxPermission::Manage));

        let again = json!({ "userName": "anna@example.com" });
        let taken = directory.sent(Method::POST, USERS, again).await.has_status(StatusCode::CONFLICT);
        assert_eq!(taken["scimType"], json!("uniqueness"));
        directory.add_user("ben@elsewhere.example", "8").await;
        let mailboxes = rig.signed_in("alice").await.get("/api/v1/mailboxes").await.is_ok();
        assert_eq!(texts_of(mailboxes.items(), "address"), ["anna@example.com"]);
    }

    async fn the_policy_decides_whether_mailboxes_are_made(store) {
        let directory = Directory::new(store).await;
        let policy = json!({ "createsMailboxes": false });
        directory.rig.signed_in("alice").await.patch("/api/v1/policy", policy).await.is_ok();
        directory.add_user("anna@example.com", "7").await;
        let mailboxes = directory.rig.signed_in("alice").await.get("/api/v1/mailboxes").await.is_ok();
        assert!(mailboxes.items().is_empty());
    }

    async fn people_are_found_changed_and_disabled(store) {
        let directory = Directory::new(store).await;
        let id = directory.add_user("anna@example.com", "7").await.id();
        directory.add_user("ben@example.com", "8").await;
        for filter in ["userName%20eq%20%22Anna@example.com%22", "externalId%20eq%20%227%22"] {
            let answer = directory.client.get(&format!("{USERS}?filter={filter}")).await.is_ok();
            assert_eq!(texts_of(found(&answer), "id"), [id.as_str()], "{filter}");
        }
        let nobody = directory.client.get(&format!("{USERS}?filter=userName%20eq%20%22nobody%22")).await.is_ok();
        assert!(found(&nobody).is_empty());
        directory.client.get(&format!("{USERS}?filter=title%20co%20%22x%22")).await.has_status(StatusCode::BAD_REQUEST);
        let page = directory.client.get(&format!("{USERS}?startIndex=2&count=1")).await.is_ok();
        assert_eq!((&page["totalResults"], &page["itemsPerPage"]), (&json!(3), &json!(1)));

        let path = format!("{USERS}/{id}");
        let anna = directory.rig.signed_in("anna@example.com").await;
        let renamed = directory.patch(&path, json!([{ "op": "Replace", "path": "displayName", "value": "Anna L." }]));
        assert_eq!(renamed.await.is_ok()["displayName"], json!("Anna L."));
        anna.get("/api/v1/me").await.is_ok();
        for off in [json!([{ "op": "Replace", "path": "active", "value": "False" }]),
            json!([{ "op": "replace", "value": { "active": false } }])]
        {
            assert_eq!(directory.patch(&path, off).await.is_ok()["active"], json!(false));
            assert!(!directory.rig.user("anna@example.com").await.enabled);
            let on = json!([{ "op": "replace", "path": "active", "value": true }]);
            assert_eq!(directory.patch(&path, on).await.is_ok()["active"], json!(true));
        }
        anna.get("/api/v1/me").await.has_status(StatusCode::UNAUTHORIZED);

        let whole = json!({ "userName": "anna.lee@example.com", "displayName": "Anna", "externalId": "7" });
        let replaced = directory.sent(Method::PUT, &path, whole).await.is_ok();
        assert_eq!(replaced.string("userName"), "anna.lee@example.com");
        directory.client.delete(&path).await.has_no_content();
        directory.client.get(&path).await.has_status(StatusCode::NOT_FOUND);
    }

    async fn a_group_of_the_directory_has_an_address_and_keeps_its_outsiders(store) {
        let directory = Directory::new(store).await;
        let anna = directory.add_user("anna@example.com", "7").await.id();
        let ben = directory.add_user("ben@example.com", "8").await.id();
        let group = json!({ "displayName": "Sales Team", "externalId": "g1", "members": [{ "value": anna }] });
        let made = directory.sent(Method::POST, GROUPS, group).await.is_created();
        assert_eq!(texts_of(items_of(&made["members"]), "value"), [anna.as_str()]);
        let alice = directory.rig.signed_in("alice").await;
        let groups = alice.get("/api/v1/groups").await.is_ok();
        let shown = one_with(&groups["items"], "address", "sales-team@example.com");
        let members = json!({ "members": [{ "address": "anna@example.com" }, { "address": "lan@customer.example" }] });
        let own = format!("/api/v1/groups/{}", shown["id"].as_str().expect("an id"));
        alice.patch(&own, members).await.is_ok();

        let path = format!("{GROUPS}/{}", made.id());
        let more = directory.patch(&path, json!([{ "op": "add", "path": "members", "value": [{ "value": ben }] }]));
        more.await.is_ok();
        let unknown = "0".repeat(32);
        let nobody = json!([
            { "op": "remove", "path": format!("members[value eq \"{unknown}\"]") },
            { "op": "remove", "path": "members", "value": [{ "value": unknown }] },
            { "op": "remove", "path": "members", "value": { "value": unknown } },
        ]);
        let same = directory.patch(&path, nobody).await.is_ok();
        assert_eq!(items_of(&same["members"]).len(), 2, "somebody unknown is not everybody");
        let less = json!([{ "op": "remove", "path": format!("members[value eq \"{anna}\"]") }]);
        let left = directory.patch(&path, less).await.is_ok();
        assert_eq!(texts_of(items_of(&left["members"]), "value"), [ben.as_str()]);
        let kept = alice.get(&own).await.is_ok();
        let mut kept = texts_of(items_of(&kept["members"]), "address");
        kept.sort_unstable();
        assert_eq!(kept, ["ben@example.com", "lan@customer.example"]);
        directory.client.delete(&path).await.has_no_content();
        assert!(alice.get("/api/v1/groups").await.is_ok().items().is_empty());
    }

    async fn what_a_directory_sends_is_checked_like_everything_else(store) {
        let directory = Directory::new(store).await;
        let too_long = "x".repeat(201);
        for external_id in [too_long.as_str(), "a\u{0}b"] {
            let user = json!({ "userName": "ben@example.com", "externalId": external_id });
            directory.sent(Method::POST, USERS, user).await.has_status(StatusCode::BAD_REQUEST);
            let group = json!({ "displayName": "Sales", "externalId": external_id });
            directory.sent(Method::POST, GROUPS, group).await.has_status(StatusCode::BAD_REQUEST);
        }

        let anna = directory.add_user("anna@example.com", "7").await;
        let path = format!("{USERS}/{}", anna.id());
        let name = json!([{ "op": "replace", "path": "displayName", "value": format!("An\u{0}na{too_long}") }]);
        let renamed = directory.patch(&path, name).await.is_ok();
        assert_eq!(renamed.string("displayName"), format!("Anna{}", "x".repeat(196)));
        let external_id = json!([{ "op": "replace", "path": "externalId", "value": too_long }]);
        directory.patch(&path, external_id).await.has_status(StatusCode::BAD_REQUEST);
    }

    async fn a_directory_reaches_its_own_company_only(store) {
        let directory = Directory::new(store).await;
        let rig = &directory.rig;
        for name in ["bob", "root"] {
            let path = format!("{USERS}/{}", rig.user(name).await.id);
            directory.client.get(&path).await.has_status(StatusCode::NOT_FOUND);
            directory.client.delete(&path).await.has_status(StatusCode::NOT_FOUND);
        }

        let alice = format!("{USERS}/{}", rig.user("alice").await.id);
        directory.client.delete(&alice).await.has_status(StatusCode::FORBIDDEN);
        let whole = rig.acme_key().await;
        whole.delete(&alice).await.has_status(StatusCode::CONFLICT);
        assert!(rig.user("alice").await.enabled);
        rig.key_with(&rig.acme, &[Scope::Mailboxes]).await.get(USERS).await.has_status(StatusCode::FORBIDDEN);
        rig.anonymous().get(USERS).await.has_status(StatusCode::UNAUTHORIZED);
    }
}

on_sqlite_store! {
    async fn the_directory_learns_what_this_server_can_do(store) {
        let directory = Directory::new(store).await;
        let config = directory.client.get("/scim/v2/ServiceProviderConfig").await.is_ok();
        assert_eq!((&config["patch"]["supported"], &config["bulk"]["supported"]), (&json!(true), &json!(false)));
        let kinds = directory.client.get("/scim/v2/ResourceTypes").await.is_ok();
        assert_eq!(texts_of(found(&kinds), "id"), ["User", "Group"]);
        assert_eq!(found(&directory.client.get("/scim/v2/Schemas").await.is_ok()).len(), 2);
        directory.client.get("/scim/v2/Unknown").await.has_status(StatusCode::NOT_FOUND);
    }
}
