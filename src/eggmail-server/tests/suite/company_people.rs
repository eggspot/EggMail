use eggmail_core::ids;
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{DashboardRole, MailboxPermission};
use http::StatusCode;
use serde_json::{Value, json};

use crate::api_mail::{OWN_MAILBOXES, has_reason};
use crate::api_rig::{ApiRig, Client, items_of, one_with, texts_of};
use crate::user_rig::PASSWORD;

pub(crate) const PEOPLE: &str = "/api/v1/people";
const NEW_PASSWORD: &str = "a brand new password";

impl ApiRig {
    pub(crate) async fn person_path(&self, name: &str) -> String {
        format!("{PEOPLE}/{}", ids::compact(self.user(name).await.id))
    }

    async fn limited_administrator(&self, scopes: &[&str]) -> Client {
        let alice = self.signed_in("alice").await;
        let person = json!({ "userName": "helper", "role": "tenant", "scopes": scopes, "password": PASSWORD });
        alice.post(PEOPLE, person).await.is_created();
        let first = self.anonymous().sign_in("helper", PASSWORD).await.is_ok();
        assert!(first.header("Set-Cookie").is_some());
        let helper = self.signed_in("helper").await;
        let change = json!({ "currentPassword": PASSWORD, "newPassword": NEW_PASSWORD });
        helper.post("/api/v1/me/password", change).await.has_no_content();
        self.signed_in("helper").await
    }
}

on_both_stores! {
    async fn a_person_and_their_mailbox_are_made_in_one_step(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let person = json!({ "name": "Anna Lee", "externalId": "hr-7", "mailbox": { "address": "Anna@Example.com" } });
        let made = alice.post(PEOPLE, person).await.is_created();
        assert_eq!((made.string("userName"), made.string("name")), ("anna@example.com", "Anna Lee"));
        assert_eq!((made.string("role"), &made["scopes"]), ("member", &Value::Null));
        assert_eq!((&made["enabled"], &made["hasSecondFactor"]), (&json!(true), &json!(false)));
        let [mailbox] = items_of(&made["mailboxes"]) else {
            panic!("one mailbox is expected: {made:?}");
        };
        assert_eq!((&mailbox["address"], &mailbox["permission"]), (&json!("anna@example.com"), &json!("manage")));
        assert_eq!(made.header("Location"), Some(format!("{PEOPLE}/{}", made.id()).as_str()));

        let password = made.string("password");
        rig.anonymous().sign_in("anna@example.com", password).await.is_ok();
        let anna = rig.signed_in("anna@example.com").await;
        assert_eq!(anna.get("/api/v1/me").await.is_ok()["mustChangePassword"], json!(true));
        anna.get(OWN_MAILBOXES).await.is_problem(ErrorCode::PasswordChangeRequired);
        let change = json!({ "currentPassword": password, "newPassword": NEW_PASSWORD });
        anna.post("/api/v1/me/password", change).await.has_no_content();
        assert_eq!(texts_of(anna.get(OWN_MAILBOXES).await.is_ok().items(), "address"), ["anna@example.com"]);

        let shown = alice.get(&format!("{PEOPLE}/{}", made.id())).await.is_ok();
        assert_eq!((&shown["password"], &shown["mailboxes"]), (&Value::Null, &made["mailboxes"]));
        let everybody = alice.get(PEOPLE).await.is_ok();
        assert_eq!(texts_of(everybody.items(), "userName"), ["alice", "anna@example.com"]);
    }

    async fn a_person_is_not_made_when_their_mailbox_cannot_be(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        rig.open_mailbox(&rig.acme, "taken@example.com", &[]).await;
        let taken = json!({ "userName": "ben", "mailbox": { "address": "taken@example.com" } });
        alice.post(PEOPLE, taken).await.is_problem(ErrorCode::Conflict);
        let elsewhere = json!({ "userName": "ben", "mailbox": { "address": "ben@globex.test" } });
        assert!(alice.post(PEOPLE, elsewhere).await.status.is_client_error());
        assert_eq!(texts_of(alice.get(PEOPLE).await.is_ok().items(), "userName"), ["alice"]);

        alice.post(PEOPLE, json!({})).await.is_invalid(&["userName"]);
        alice.post(PEOPLE, json!({ "userName": "alice" })).await.is_invalid(&["userName"]);
        alice.post(PEOPLE, json!({ "userName": "ben", "role": "admin" })).await.is_invalid(&["role"]);
        alice.post(PEOPLE, json!({ "userName": "ben", "password": "short" })).await.is_invalid(&["password"]);
    }

    async fn nobody_gives_or_changes_rights_they_do_not_have(store) {
        let rig = ApiRig::new(store).await;
        let helper = rig.limited_administrator(&["people", "domains"]).await;
        helper.get("/api/v1/domains").await.is_ok();
        helper.get("/api/v1/webhooks").await.is_problem(ErrorCode::Forbidden);
        helper.get("/api/v1/audit").await.is_problem(ErrorCode::Forbidden);
        let me = helper.get("/api/v1/me").await.is_ok();
        assert_eq!(me["scopes"], json!(["domains", "people"]));

        helper.post(PEOPLE, json!({ "userName": "carl" })).await.is_created();
        let same = json!({ "userName": "dora", "role": "tenant", "scopes": ["domains"] });
        helper.post(PEOPLE, same).await.is_created();
        for scopes in [json!(null), json!(["domains", "webhooks"])] {
            let more = json!({ "userName": "emil", "role": "tenant", "scopes": scopes });
            has_reason(helper.post(PEOPLE, more).await, ErrorCode::Forbidden, "more_rights");
        }

        let mailbox = json!({ "userName": "emil", "mailbox": { "address": "emil@example.com" } });
        helper.post(PEOPLE, mailbox).await.is_problem(ErrorCode::Forbidden);
        let alice = rig.person_path("alice").await;
        assert_eq!(helper.get(&alice).await.is_ok()["mayChange"], json!(false));
        for answer in [
            helper.patch(&alice, json!({ "enabled": false })).await,
            helper.delete(&alice).await,
            helper.post(&format!("{alice}/reset-password"), json!({})).await,
            helper.delete(&format!("{alice}/sessions")).await,
            helper.delete(&format!("{alice}/second-factors")).await,
        ] {
            has_reason(answer, ErrorCode::Forbidden, "more_rights");
        }
        let service = json!({ "name": "Mine", "issuer": "https://helper.example", "clientId": "x", "linksByAddress": true });
        let service = helper.put("/api/v1/identity-provider", service).await;
        has_reason(service, ErrorCode::Forbidden, "more_rights");
        has_reason(helper.delete("/api/v1/identity-provider").await, ErrorCode::Forbidden, "more_rights");
        let own = rig.person_path("helper").await;
        has_reason(helper.patch(&own, json!({ "scopes": null })).await, ErrorCode::Forbidden, "more_rights");
    }

    async fn the_last_administrator_with_every_right_stays(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let own = rig.person_path("alice").await;
        has_reason(alice.delete(&own).await, ErrorCode::Conflict, "own_account");
        for change in [json!({ "enabled": false }), json!({ "role": "member" }), json!({ "scopes": ["people"] })] {
            has_reason(alice.patch(&own, change).await, ErrorCode::Conflict, "last_admin");
        }

        let second = json!({ "userName": "amy", "role": "tenant", "scopes": ["people"] });
        let amy = alice.post(PEOPLE, second).await.is_created().id();
        has_reason(alice.patch(&own, json!({ "role": "member" })).await, ErrorCode::Conflict, "last_admin");
        alice.patch(&format!("{PEOPLE}/{amy}"), json!({ "scopes": null })).await.is_ok();
        assert_eq!(alice.patch(&own, json!({ "role": "member" })).await.is_ok()["role"], json!("member"));
    }

    async fn people_of_another_company_are_not_there(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        for name in ["bob", "root"] {
            let path = rig.person_path(name).await;
            alice.get(&path).await.is_problem(ErrorCode::NotFound);
            alice.patch(&path, json!({ "enabled": false })).await.is_problem(ErrorCode::NotFound);
            alice.delete(&path).await.is_problem(ErrorCode::NotFound);
            assert!(rig.user(name).await.enabled);
        }

        rig.key_with(&rig.acme, &[Scope::People]).await.get(PEOPLE).await.is_ok();
        rig.key_with(&rig.acme, &[Scope::Mailboxes]).await.get(PEOPLE).await.is_problem(ErrorCode::Forbidden);
        rig.anonymous().get(PEOPLE).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn disabling_and_new_rights_sign_a_person_out(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let mailbox = rig.open_mailbox(&rig.acme, "ben@example.com", &[]).await;
        let user = rig.add_user("ben", DashboardRole::Member, Some(&rig.acme)).await;
        rig.permit(&user, &mailbox, MailboxPermission::Send).await;
        let path = rig.person_path("ben").await;
        let ben = rig.signed_in("ben").await;
        alice.patch(&path, json!({ "name": "Ben" })).await.is_ok();
        ben.get(OWN_MAILBOXES).await.is_ok();
        alice.patch(&path, json!({ "role": "tenant", "scopes": ["domains"] })).await.is_ok();
        ben.get(OWN_MAILBOXES).await.is_problem(ErrorCode::Unauthorized);

        let ben = rig.signed_in("ben").await;
        ben.get(OWN_MAILBOXES).await.is_ok();
        alice.delete(&format!("{path}/sessions")).await.has_no_content();
        ben.get(OWN_MAILBOXES).await.is_problem(ErrorCode::Unauthorized);
        let ben = rig.signed_in("ben").await;
        alice.patch(&path, json!({ "enabled": false })).await.is_ok();
        ben.get(OWN_MAILBOXES).await.is_problem(ErrorCode::Unauthorized);
        assert_ne!(rig.anonymous().sign_in("ben", PASSWORD).await.status, StatusCode::OK);

        alice.delete(&path).await.has_no_content();
        alice.get(&path).await.is_problem(ErrorCode::NotFound);
        assert!(rig.config.mailbox(mailbox.id).await.expect("the mailboxes are readable").is_some());
    }

    async fn a_forgotten_password_is_replaced_once(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        rig.add_user("ben", DashboardRole::Member, Some(&rig.acme)).await;
        let path = format!("{}/reset-password", rig.person_path("ben").await);
        alice.post(&path, json!({ "password": "short" })).await.is_invalid(&["password"]);
        let given = alice.post(&path, json!({})).await.is_ok().string("password").to_owned();
        rig.anonymous().sign_in("ben", PASSWORD).await.is_problem(ErrorCode::Unauthorized);
        rig.anonymous().sign_in("ben", &given).await.is_ok();
        assert_eq!(rig.signed_in("ben").await.get("/api/v1/me").await.is_ok()["mustChangePassword"], json!(true));
    }

    async fn the_policy_of_the_company_is_changed_by_the_right_people(store) {
        const POLICY: &str = "/api/v1/policy";
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let policy = alice.get(POLICY).await.is_ok();
        assert_eq!((&policy["requiresSecondFactor"], &policy["shortestPassword"]), (&json!(false), &json!(10)));
        assert_eq!((policy.string("dangerousFiles"), &policy["keepsAuditDays"]), ("hold", &json!(400)));
        let changed = alice.patch(POLICY, json!({ "shortestPassword": 14, "keepsMailDays": 365 })).await.is_ok();
        assert_eq!((&changed["shortestPassword"], &changed["keepsMailDays"]), (&json!(14), &json!(365)));
        assert_eq!(alice.patch(POLICY, json!({ "keepsMailDays": null })).await.is_ok()["keepsMailDays"], json!(null));
        alice.patch(POLICY, json!({})).await.is_invalid(&["$"]);
        alice.patch(POLICY, json!({ "shortestPassword": 4 })).await.is_invalid(&["shortestPassword"]);
        alice.patch(POLICY, json!({ "dangerousFileTypes": ["a b"] })).await.is_invalid(&["dangerousFileTypes"]);
        let nowhere = alice.patch(POLICY, json!({ "onlyCompanySignIn": true })).await;
        has_reason(nowhere, ErrorCode::Conflict, "no_identity_provider");

        let too_short = json!({ "userName": "ben", "password": "twelve chars" });
        alice.post(PEOPLE, too_short).await.is_invalid(&["password"]);
        let other = rig.signed_in("bob").await.get(POLICY).await.is_ok();
        assert_eq!(other["shortestPassword"], json!(10), "a policy belongs to one company");

        let people = rig.key_with(&rig.acme, &[Scope::People]).await;
        people.patch(POLICY, json!({ "allowsAppPasswords": false })).await.is_ok();
        for change in [json!({ "keepsMailDays": 30 }), json!({ "forwarding": "nobody" })] {
            people.patch(POLICY, change).await.is_problem(ErrorCode::Forbidden);
        }
        let entries = alice.get("/api/v1/audit?action=policy.change").await.is_ok();
        assert!(!entries.items().is_empty(), "{entries:?}");
    }

    async fn a_group_has_an_address_of_the_company_and_members(store) {
        const GROUPS: &str = "/api/v1/groups";
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        rig.open_mailbox(&rig.acme, "anna@example.com", &[]).await;
        let team = json!({
            "address": "Team@example.com",
            "name": "Everybody",
            "members": [{ "address": "anna@example.com", "isModerator": true }, { "address": "lan@customer.example" }],
        });
        let made = alice.post(GROUPS, team.clone()).await.is_created();
        assert_eq!((made.string("address"), made.string("whoMayWrite")), ("team@example.com", "company"));
        assert_eq!(texts_of(items_of(&made["members"]), "address"), ["anna@example.com", "lan@customer.example"]);
        let listed = alice.get(GROUPS).await.is_ok();
        assert_eq!(*one_with(&listed["items"], "address", "team@example.com"), made.json);

        let path = format!("{GROUPS}/{}", made.id());
        let moderated = alice.patch(&path, json!({ "isModerated": true, "whoMayWrite": "everyone" })).await.is_ok();
        assert_eq!((&moderated["isModerated"], &moderated["members"]), (&json!(true), &made["members"]));
        let without_moderator = json!({ "members": [{ "address": "lan@customer.example" }] });
        alice.patch(&path, without_moderator).await.is_invalid(&["members"]);
        alice.patch(&path, json!({ "whoMayWrite": "friends" })).await.is_invalid(&["whoMayWrite"]);
        alice.post(GROUPS, json!({ "address": "team@elsewhere.example" })).await.is_invalid(&["address"]);
        for taken in ["anna@example.com", "team@example.com"] {
            has_reason(alice.post(GROUPS, json!({ "address": taken })).await, ErrorCode::Conflict, "address_taken");
        }
        let mailbox = json!({ "address": "team@example.com" });
        alice.post("/api/v1/mailboxes", mailbox).await.is_problem(ErrorCode::Conflict);

        rig.signed_in("bob").await.get(&path).await.is_problem(ErrorCode::NotFound);
        alice.delete(&path).await.has_no_content();
        alice.get(&path).await.is_problem(ErrorCode::NotFound);
    }
}
