use eggmail_core::{ids, timestamps};
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::security::app_passwords::AppPasswords;
use eggmail_storage::records::{DashboardRole, MailboxPermission};
use serde_json::json;

use crate::api_mail::{ANNA, MailRig, has_reason};
use crate::api_rig::{Answer, ApiRig};
use crate::stores::{MINUTE, TestStore};

const OWN: &str = "/api/v1/mail/app-passwords";
const MOST_PER_PERSON: usize = 20;

impl ApiRig {
    async fn app_passwords_of(&self, name: &str) -> String {
        format!("/api/v1/admin/users/{}/app-passwords", ids::compact(self.user(name).await.id))
    }

    async fn opens_the_mailbox(&self, password: &str) -> bool {
        let app_passwords = AppPasswords::new(self.config.clone(), self.clock.clone());
        app_passwords.account_of(ANNA, password).await.expect("the app passwords are readable").is_some()
    }

    fn is_logged(&self, start: &str) -> bool {
        self.logged().iter().any(|line| line.starts_with(start))
    }
}

fn place_of(created: &Answer) -> String {
    created.header("Location").expect("a location").to_owned()
}

on_both_stores! {
    async fn a_person_makes_and_deletes_passwords_for_their_apps(store) {
        let rig = MailRig::new(store).await;
        let created = rig.anna.post(OWN, json!({ "name": " Điện thoại " })).await.is_created();
        let password = created.string("password").to_owned();
        let expected = json!({
            "id": created.id(),
            "name": "Điện thoại",
            "createdAt": timestamps::iso_milliseconds(rig.now()),
            "lastUsedAt": null,
            "password": password,
        });
        assert_eq!(created.json, expected);
        assert_eq!(place_of(&created), format!("{OWN}/{}", created.id()));
        assert_eq!(password.split('-').map(str::len).collect::<Vec<_>>(), [4; 5], "{}", password.len());

        rig.clock.advance(MINUTE);
        assert!(rig.opens_the_mailbox(&password).await);
        let listed = rig.anna.get(OWN).await.is_ok();
        let [shown] = listed.items() else { panic!("one app password: {listed:?}") };
        assert_eq!(shown["lastUsedAt"], timestamps::iso_milliseconds(rig.now()));
        assert_eq!(shown.get("password"), None, "a password is shown once");
        assert!(!rig.logged().iter().any(|line| line.contains(&password)));

        rig.anna.delete(&place_of(&created)).await.has_no_content();
        rig.anna.delete(&place_of(&created)).await.is_problem(ErrorCode::NotFound);
        assert!(!rig.opens_the_mailbox(&password).await);
    }

    async fn an_app_password_needs_a_name(store) {
        let rig = MailRig::new(store).await;
        for name in [json!(null), json!(""), json!("  "), json!("x".repeat(101)), json!("a\nb")] {
            rig.anna.post(OWN, json!({ "name": name })).await.is_invalid(&["name"]);
        }

        assert!(rig.anna.get(OWN).await.is_ok().items().is_empty());
    }

    async fn a_person_has_a_limited_number_of_app_passwords(store) {
        let rig = MailRig::new(store).await;
        let mut last = None;
        for number in 0..MOST_PER_PERSON {
            last = Some(rig.anna.post(OWN, json!({ "name": format!("App {number}") })).await.is_created());
        }

        let one_more = json!({ "name": "One more" });
        has_reason(rig.anna.post(OWN, one_more.clone()).await, ErrorCode::Conflict, "too_many_app_passwords");
        rig.anna.delete(&place_of(&last.expect("a password was made"))).await.has_no_content();
        rig.anna.post(OWN, one_more).await.is_created();
    }

    async fn an_access_token_makes_no_lasting_password(store) {
        let rig = MailRig::new(store).await;
        let created = rig.anna.post(OWN, json!({ "name": "Phone" })).await.is_created();
        let token = rig.token_of("anna").await;
        let refused = token.post(OWN, json!({ "name": "Laptop" })).await;
        has_reason(refused, ErrorCode::Forbidden, "sign_in_required");
        assert_eq!(token.get(OWN).await.is_ok().items().len(), 1);
        token.delete(&place_of(&created)).await.has_no_content();
    }

    async fn nobody_reaches_the_app_passwords_of_somebody_else(store) {
        let rig = MailRig::new(store).await;
        let carl = rig.member("carl", MailboxPermission::Manage).await;
        let created = rig.anna.post(OWN, json!({ "name": "Phone" })).await.is_created();
        assert!(carl.get(OWN).await.is_ok().items().is_empty());
        carl.delete(&place_of(&created)).await.is_problem(ErrorCode::NotFound);
        assert!(rig.opens_the_mailbox(created.string("password")).await);
    }

    async fn a_platform_manages_the_app_passwords_of_its_people(store) {
        let rig = MailRig::new(store).await;
        let platform = rig.admin_key_with(&["users"]).await;
        let path = rig.app_passwords_of("anna").await;
        let created = platform.post(&path, json!({ "name": "Phone" })).await.is_created();
        assert_eq!(place_of(&created), format!("{path}/{}", created.id()));
        assert!(rig.opens_the_mailbox(created.string("password")).await);
        assert_eq!(platform.get(&path).await.is_ok().items().len(), 1);
        assert_eq!(rig.anna.get(OWN).await.is_ok().items().len(), 1);

        let of_alice = format!("{}/{}", rig.app_passwords_of("alice").await, created.id());
        platform.delete(&of_alice).await.is_problem(ErrorCode::NotFound);
        platform.delete(&place_of(&created)).await.has_no_content();
        assert!(!rig.opens_the_mailbox(created.string("password")).await);
        for event in ["created", "deleted"] {
            let line = format!("Information api: Dashboard user app password {event}: actor admin key platform, user ");
            assert!(rig.is_logged(&line), "{event}: {:?}", rig.logged());
        }
    }

    async fn there_is_no_app_password_for_somebody_without_mail(store) {
        let rig = MailRig::new(store).await;
        let root = rig.signed_in("root").await;
        let of_an_administrator = rig.app_passwords_of("root").await;
        let refused = root.post(&of_an_administrator, json!({ "name": "Phone" })).await;
        has_reason(refused, ErrorCode::Conflict, "user_is_admin");
        root.get(&format!("/api/v1/admin/users/{}/app-passwords", ids::compact(ids::new_id())))
            .await
            .is_problem(ErrorCode::NotFound);
    }

    async fn an_app_password_follows_the_state_of_its_person(store) {
        let rig = MailRig::new(store).await;
        let created = rig.anna.post(OWN, json!({ "name": "Phone" })).await.is_created();
        let password = created.string("password");
        let path = format!("/api/v1/admin/users/{}", ids::compact(rig.user("anna").await.id));
        let root = rig.signed_in("root").await;
        for (is_enabled, opens) in [(false, false), (true, true)] {
            root.patch(&path, json!({ "enabled": is_enabled })).await.is_ok();
            assert_eq!(rig.opens_the_mailbox(password).await, opens, "{is_enabled}");
        }

        rig.suspend(&rig.acme).await;
        assert!(!rig.opens_the_mailbox(password).await);
        rig.config.upsert_tenant(&rig.acme).await.expect("the tenant is saved");
        assert!(rig.opens_the_mailbox(password).await);
        let anna = rig.user("anna").await;
        rig.config.remove_mailbox_member(rig.mailbox.id, anna.id).await.expect("the member is removed");
        assert!(!rig.opens_the_mailbox(password).await);
        assert_eq!(anna.role, DashboardRole::Member);
    }
}
