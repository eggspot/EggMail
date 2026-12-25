use eggmail_server::api::errors::ErrorCode;
use eggmail_server::webhook_networks::SETTING_KEY;
use eggmail_storage::records::{DashboardRole, Setting};
use http::StatusCode;
use serde_json::{Value, json};

use crate::api_mail::{OWN_MAILBOXES, has_reason};
use crate::api_rig::{Answer, ApiRig, one_with, with_settings};
use crate::external_sign_in::{cookie_in, cookies_of, location_of};
use crate::fake_oidc_provider::{CLIENT_ID, CLIENT_SECRET, FakeOidcProvider};
use crate::stores::TestStore;
use crate::user_rig::PASSWORD;

const PROVIDER: &str = "/api/v1/identity-provider";
const COMPANY: &str = "/api/v1/session/company?address=";
const START: &str = "/api/v1/session/oidc";
const ANNA: &str = "anna@example.com";

struct CompanyRig {
    rig: ApiRig,
    provider: FakeOidcProvider,
}

fn as_anna(claims: &mut Value) {
    claims["email"] = json!("Anna@Example.com");
}

fn as_anna_unverified(claims: &mut Value) {
    claims["email"] = json!(ANNA);
    claims["email_verified"] = json!(false);
}

impl CompanyRig {
    async fn new(store: TestStore) -> Self {
        let provider = FakeOidcProvider::start(&store.clock).await;
        let rig = ApiRig::with(store, with_settings(&[("Dashboard:PublicUrl", "https://mail.example.com")])).await;
        rig.add_user(ANNA, DashboardRole::Member, Some(&rig.acme)).await;
        let allowed = Setting {
            key: SETTING_KEY.to_owned(),
            tenant_id: Some(rig.acme.id),
            value_json: json!("127.0.0.0/8").to_string(),
            updated_at: rig.now(),
        };
        rig.config.set_setting(&allowed).await.expect("the setting is saved");
        let rig = Self { rig, provider };
        rig.set(json!({})).await.is_ok();
        rig
    }

    async fn set(&self, members: Value) -> Answer {
        let mut provider = json!({
            "name": "Acme", "issuer": self.provider.issuer(), "clientId": CLIENT_ID, "clientSecret": CLIENT_SECRET,
        });
        for (name, value) in members.as_object().expect("members") {
            provider[name] = value.clone();
        }

        self.rig.signed_in("alice").await.put(PROVIDER, provider).await
    }

    async fn sign_in_as(&self, subject: &str) -> Answer {
        let visitor = self.rig.anonymous();
        let started = visitor.get(&format!("{START}?company={ANNA}&returnTo=/mail/")).await;
        let started = started.has_status(StatusCode::FOUND);
        let approved = self.provider.approve(location_of(&started), subject);
        let visitor = visitor.with("Cookie", &cookie_in(&started, "eggmail_sign_in"));
        visitor.get(&format!("{START}/callback?{approved}")).await.has_status(StatusCode::FOUND)
    }

    async fn is_refused_as(&self, subject: &str, problem: &str) {
        let answer = self.sign_in_as(subject).await;
        assert_eq!(location_of(&answer), format!("/mail/?signInError={problem}"));
        assert!(!cookies_of(&answer).iter().any(|cookie| cookie.starts_with("eggmail_session=")));
    }
}

on_both_stores! {
    async fn a_person_is_found_by_their_verified_address_once_and_by_their_id_afterwards(store) {
        let rig = CompanyRig::new(store).await;
        rig.provider.writes_tokens_with(|_| {}, as_anna_unverified);
        rig.is_refused_as("subject-1", "not_linked").await;
        rig.provider.writes_tokens_with(|_| {}, as_anna);
        let answer = rig.sign_in_as("subject-1").await;
        assert_eq!(location_of(&answer), "/mail/");
        let anna = rig.rig.anonymous().with("Cookie", &cookie_in(&answer, "eggmail_session"));
        assert_eq!(anna.get("/api/v1/me").await.is_ok().string("user"), ANNA);

        rig.is_refused_as("subject-2", "not_linked").await;
        rig.provider.writes_tokens_with(|_| {}, |claims| claims["email"] = json!("renamed@example.com"));
        assert_eq!(location_of(&rig.sign_in_as("subject-1").await), "/mail/");
    }

    async fn who_signs_in_with_the_company_needs_no_new_password(store) {
        let rig = CompanyRig::new(store).await;
        let alice = rig.rig.signed_in("alice").await;
        let made = alice.post("/api/v1/people", json!({ "userName": "ben@example.com" })).await.is_created();
        let by_password = rig.rig.anonymous().sign_in("ben@example.com", made.string("password")).await.is_ok();
        let by_password = rig.rig.anonymous().with("Cookie", &cookie_in(&by_password, "eggmail_session"));
        assert_eq!(by_password.get("/api/v1/me").await.is_ok()["mustChangePassword"], json!(true));

        rig.provider.writes_tokens_with(|_| {}, |claims| claims["email"] = json!("ben@example.com"));
        let ben = rig.sign_in_as("subject-of-ben").await;
        let ben = rig.rig.anonymous().with("Cookie", &cookie_in(&ben, "eggmail_session"));
        assert_eq!(ben.get("/api/v1/me").await.is_ok()["mustChangePassword"], json!(false));
        ben.get(OWN_MAILBOXES).await.is_ok();
    }

    async fn only_people_of_the_company_on_its_own_domains_are_found(store) {
        let rig = CompanyRig::new(store).await;
        let acme = &rig.rig;
        acme.add_user("carl@globex.test", DashboardRole::Member, Some(&acme.globex)).await;
        acme.add_user("dora@elsewhere.example", DashboardRole::Member, Some(&acme.acme)).await;
        rig.provider.writes_tokens_with(|_| {}, |claims| claims["email"] = json!("carl@globex.test"));
        rig.is_refused_as("carl", "not_linked").await;
        rig.provider.writes_tokens_with(|_| {}, |claims| claims["email"] = json!("dora@elsewhere.example"));
        rig.is_refused_as("dora", "not_linked").await;

        rig.provider.writes_tokens_with(|_| {}, as_anna);
        rig.set(json!({ "linksByAddress": false })).await.is_ok();
        rig.is_refused_as("anna", "not_linked").await;
        rig.set(json!({ "enabled": false })).await.is_ok();
        acme.anonymous().get(&format!("{COMPANY}{ANNA}")).await.is_problem(ErrorCode::NotFound);
    }

    async fn a_company_can_close_the_door_for_passwords(store) {
        let rig = CompanyRig::new(store).await;
        let alice = rig.rig.signed_in("alice").await;
        let company = rig.rig.anonymous().get(&format!("{COMPANY}{ANNA}")).await.is_ok();
        assert_eq!(company.json, json!({ "name": "Acme" }));
        alice.patch("/api/v1/policy", json!({ "onlyCompanySignIn": true })).await.is_ok();
        let refused = rig.rig.anonymous().sign_in(ANNA, PASSWORD).await;
        has_reason(refused, ErrorCode::Forbidden, "company_sign_in_required");
        rig.rig.anonymous().sign_in("alice", PASSWORD).await.is_ok();
        rig.provider.writes_tokens_with(|_| {}, as_anna);
        assert_eq!(location_of(&rig.sign_in_as("subject-1").await), "/mail/");
        has_reason(rig.set(json!({ "enabled": false })).await, ErrorCode::Conflict, "only_company_sign_in");
        has_reason(alice.delete(PROVIDER).await, ErrorCode::Conflict, "only_company_sign_in");
    }

    async fn the_secret_of_the_service_is_kept_but_never_shown(store) {
        let rig = CompanyRig::new(store).await;
        let alice = rig.rig.signed_in("alice").await;
        let shown = alice.get(PROVIDER).await.is_ok();
        assert_eq!(shown["provider"]["hasClientSecret"], json!(true));
        assert!(!shown.text().contains(CLIENT_SECRET));
        assert_eq!(shown["callbackUrl"], json!("https://mail.example.com/api/v1/session/oidc/callback"));
        let without_secret = json!({ "name": "New name", "issuer": rig.provider.issuer(), "clientId": CLIENT_ID });
        let kept = alice.put(PROVIDER, without_secret).await.is_ok();
        assert_eq!(kept["provider"]["hasClientSecret"], json!(true));
        let elsewhere = json!({ "name": "New name", "issuer": "https://other.example", "clientId": CLIENT_ID,
            "enabled": false });
        assert_eq!(alice.put(PROVIDER, elsewhere).await.is_ok()["provider"]["hasClientSecret"], json!(false));

        assert_eq!(rig.rig.signed_in("bob").await.get(PROVIDER).await.is_ok()["provider"], Value::Null);
        alice.put(PROVIDER, json!({ "name": "", "issuer": "ftp://x", "clientId": "" })).await
            .is_invalid(&["name", "issuer", "clientId"]);
        alice.delete(PROVIDER).await.has_no_content();
        assert_eq!(alice.get(PROVIDER).await.is_ok()["provider"], Value::Null);
        let entries = alice.get("/api/v1/audit").await.is_ok();
        one_with(&entries["items"], "action", "identity-provider.remove");
        assert!(!entries.text().contains(CLIENT_SECRET));
    }
}
