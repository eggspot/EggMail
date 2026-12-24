use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::security::one_time_codes::AuthenticatorSecret;
use eggmail_storage::records::DashboardRole;
use http::StatusCode;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::api_mail::{OWN_MAILBOXES, has_reason};
use crate::api_rig::{Answer, ApiRig, Client, LOCKOUT, MAX_FAILED_SIGN_INS, items_of, texts_of, with_settings};
use crate::external_sign_in::cookie_in;
use crate::passkey_device::PasskeyDevice;
use crate::stores::{MINUTE, SECOND, TestStore};
use crate::user_rig::PASSWORD;

const FACTORS: &str = "/api/v1/me/second-factors";
const SECOND_STEP: &str = "/api/v1/session/second-step";
const PASSKEY: &str = "/api/v1/session/passkey";
const SESSIONS: &str = "/api/v1/me/sessions";
const SITE: &str = "https://mail.example.com";
const PUBLIC_URL: (&str, &str) = ("Dashboard:PublicUrl", SITE);

fn code_at(secret: &str, at: OffsetDateTime) -> String {
    let secret = AuthenticatorSecret::parse(secret).expect("a secret");
    secret.code_at(at.unix_timestamp() / 30)
}

impl ApiRig {
    fn code_of(&self, secret: &str) -> String {
        code_at(secret, self.now())
    }

    async fn with_app(&self, name: &str) -> (String, Vec<String>) {
        let person = self.signed_in(name).await;
        let started = person.post_nothing(&format!("{FACTORS}/authenticator-app/start")).await.is_ok();
        let secret = started.string("secret").to_owned();
        let app = json!({ "secret": secret, "code": self.code_of(&secret), "password": PASSWORD });
        let added = person.post(&format!("{FACTORS}/authenticator-app"), app).await.is_created();
        let codes = items_of(&added["recoveryCodes"]).iter().map(|code| code.as_str().expect("a code").to_owned());
        (secret, codes.collect())
    }

    async fn asked(&self, name: &str) -> (Client, Answer) {
        let answer = self.anonymous().sign_in(name, PASSWORD).await.has_status(StatusCode::ACCEPTED);
        let cookies = answer.headers.get_all(http::header::SET_COOKIE).iter();
        assert!(cookies.into_iter().all(|cookie| !cookie.as_bytes().starts_with(b"eggmail_session=")));
        let cookie = answer.header("Set-Cookie").expect("a cookie").split(';').next().unwrap_or_default().to_owned();
        (self.anonymous().with("Cookie", &cookie), answer)
    }
}

async fn rig_with_anna(store: TestStore) -> ApiRig {
    let rig = ApiRig::with(store, with_settings(&[PUBLIC_URL])).await;
    rig.add_user("anna", DashboardRole::Member, Some(&rig.acme)).await;
    rig
}

on_both_stores! {
    async fn an_authenticator_app_is_asked_for_after_the_password(store) {
        let rig = rig_with_anna(store).await;
        let (secret, recovery_codes) = rig.with_app("anna").await;
        assert_eq!(recovery_codes.len(), 10);
        rig.pass(30 * SECOND);
        let (waiting, asked) = rig.asked("anna").await;
        assert_eq!(asked["secondStep"], json!({ "kinds": ["authenticator_app"], "passkey": null }));
        waiting.get("/api/v1/me").await.is_problem(ErrorCode::Unauthorized);

        let code = rig.code_of(&secret);
        let wrong = if code == "000000" { "111111" } else { "000000" };
        has_reason(waiting.post(SECOND_STEP, json!({ "code": wrong })).await, ErrorCode::Unauthorized, "wrong_code");
        let opened = waiting.post(SECOND_STEP, json!({ "code": code })).await.is_ok();
        let anna = rig.anonymous().with("Cookie", &cookie_in(&opened, "eggmail_session"));
        assert_eq!(anna.get("/api/v1/me").await.is_ok().string("user"), "anna");
        waiting.post(SECOND_STEP, json!({ "code": code })).await.is_problem(ErrorCode::Unauthorized);

        let (again, _) = rig.asked("anna").await;
        let used = again.post(SECOND_STEP, json!({ "code": code })).await;
        has_reason(used, ErrorCode::Unauthorized, "wrong_code");
        rig.pass(30 * SECOND);
        again.post(SECOND_STEP, json!({ "code": rig.code_of(&secret) })).await.is_ok();
    }

    async fn a_recovery_code_works_once(store) {
        let rig = rig_with_anna(store).await;
        let (_, codes) = rig.with_app("anna").await;
        let (waiting, _) = rig.asked("anna").await;
        let typed = codes[3].to_uppercase();
        waiting.post(SECOND_STEP, json!({ "recoveryCode": typed })).await.is_ok();
        let (waiting, _) = rig.asked("anna").await;
        let used = waiting.post(SECOND_STEP, json!({ "recoveryCode": codes[3] })).await;
        has_reason(used, ErrorCode::Unauthorized, "wrong_code");
        let anna = rig.signed_in("anna").await;
        assert_eq!(anna.get(FACTORS).await.is_ok()["recoveryCodesLeft"], json!(9));

        let renewed = anna.post("/api/v1/me/recovery-codes", json!({ "password": PASSWORD })).await.is_ok();
        assert_eq!(items_of(&renewed["recoveryCodes"]).len(), 10);
        let old = waiting.post(SECOND_STEP, json!({ "recoveryCode": codes[4] })).await;
        has_reason(old, ErrorCode::Unauthorized, "wrong_code");
        waiting.post(SECOND_STEP, json!({ "recoveryCode": renewed["recoveryCodes"][0] })).await.is_ok();
    }

    async fn guessed_codes_count_like_wrong_passwords_and_the_step_expires(store) {
        let rig = rig_with_anna(store).await;
        let (secret, _) = rig.with_app("anna").await;
        rig.pass(30 * SECOND);
        let (waiting, _) = rig.asked("anna").await;
        for _ in 0..MAX_FAILED_SIGN_INS {
            waiting.post(SECOND_STEP, json!({ "code": "12345" })).await.is_problem(ErrorCode::Unauthorized);
        }

        let right = json!({ "code": rig.code_of(&secret) });
        waiting.post(SECOND_STEP, right).await.is_problem(ErrorCode::RateLimited);
        rig.pass(LOCKOUT + MINUTE);
        let late = json!({ "code": rig.code_of(&secret) });
        waiting.post(SECOND_STEP, late.clone()).await.is_problem(ErrorCode::Unauthorized);
        let (fresh, _) = rig.asked("anna").await;
        fresh.post(SECOND_STEP, late).await.is_ok();
    }

    async fn the_right_password_does_not_give_new_guesses_of_the_code(store) {
        let rig = rig_with_anna(store).await;
        rig.with_app("anna").await;
        let addresses = ["198.51.100.1", "198.51.100.2", "198.51.100.3", "198.51.100.4", "198.51.100.5"];
        for address in addresses {
            let visitor = rig.anonymous().at_address(address);
            let asked = visitor.sign_in("anna", PASSWORD).await.has_status(StatusCode::ACCEPTED);
            let cookie = asked.header("Set-Cookie").expect("a cookie").split(';').next().unwrap_or_default();
            let guess = visitor.with("Cookie", cookie).post(SECOND_STEP, json!({ "code": "12345" })).await;
            guess.is_problem(ErrorCode::Unauthorized);
        }
        rig.anonymous().at_address("198.51.100.6").sign_in("anna", PASSWORD).await.is_problem(ErrorCode::RateLimited);
    }

    async fn a_passkey_is_the_second_step_or_the_whole_sign_in(store) {
        let rig = rig_with_anna(store).await;
        let anna = rig.signed_in("anna").await;
        let mut device = PasskeyDevice::on(SITE);
        let question = anna.post_nothing(&format!("{FACTORS}/passkey/start")).await.is_ok().json;
        assert_eq!((&question["siteId"], &question["userName"]), (&json!("mail.example.com"), &json!("anna")));
        let mut registration = device.register(&question);
        registration["password"] = json!(PASSWORD);
        registration["name"] = json!("Laptop");
        let added = anna.post(&format!("{FACTORS}/passkey"), registration.clone()).await.is_created();
        assert_eq!((&added["factor"]["kind"], &added["factor"]["name"]), (&json!("passkey"), &json!("Laptop")));
        let again = anna.post(&format!("{FACTORS}/passkey"), registration).await;
        has_reason(again, ErrorCode::Conflict, "expired");

        let (waiting, asked) = rig.asked("anna").await;
        let passkey = &asked["secondStep"]["passkey"];
        assert_eq!(passkey["credentials"], json!([PasskeyDevice::credential()]));
        waiting.post(SECOND_STEP, json!({ "passkey": device.answer(passkey) })).await.is_ok();

        let visitor = rig.anonymous();
        let started = visitor.post_nothing(&format!("{PASSKEY}/start")).await.is_ok();
        let cookie = started.header("Set-Cookie").expect("a cookie").split(';').next().unwrap_or_default();
        let visitor = visitor.with("Cookie", cookie);
        let answer = device.answer(&started.json);
        let opened = visitor.post(PASSKEY, json!({ "passkey": answer })).await.is_ok();
        assert_eq!(opened.string("user"), "anna");
        visitor.post(PASSKEY, json!({ "passkey": answer })).await.is_problem(ErrorCode::Unauthorized);

        let started = rig.anonymous().post_nothing(&format!("{PASSKEY}/start")).await.is_ok();
        let cookie = started.header("Set-Cookie").expect("a cookie").split(';').next().unwrap_or_default();
        device.uses = 0;
        let copied = json!({ "passkey": device.answer(&started.json) });
        let refused = rig.anonymous().with("Cookie", cookie).post(PASSKEY, copied).await;
        has_reason(refused, ErrorCode::Unauthorized, "unknown_passkey");
    }

    async fn a_company_can_ask_everybody_for_a_second_step(store) {
        let rig = rig_with_anna(store).await;
        let anna = rig.signed_in("anna").await;
        anna.get(OWN_MAILBOXES).await.is_ok();
        let policy = json!({ "requiresSecondFactor": true });
        rig.signed_in("alice").await.patch("/api/v1/policy", policy).await.is_ok();
        assert_eq!(anna.get("/api/v1/me").await.is_ok()["mustSetUpSecondFactor"], json!(true));
        anna.get(OWN_MAILBOXES).await.is_problem(ErrorCode::SecondFactorRequired);
        rig.with_app("anna").await;
        let anna = rig.signed_in("anna").await;
        assert_eq!(anna.get("/api/v1/me").await.is_ok()["mustSetUpSecondFactor"], json!(false));
        anna.get(OWN_MAILBOXES).await.is_ok();
    }

    async fn an_administrator_helps_after_a_lost_phone(store) {
        let rig = rig_with_anna(store).await;
        rig.with_app("anna").await;
        let alice = rig.signed_in("alice").await;
        let path = rig.person_path("anna").await;
        assert_eq!(alice.get(&path).await.is_ok()["hasSecondFactor"], json!(true));
        alice.delete(&format!("{path}/second-factors")).await.has_no_content();
        rig.anonymous().sign_in("anna", PASSWORD).await.is_ok();
        assert_eq!(alice.get(&path).await.is_ok()["hasSecondFactor"], json!(false));
    }

    async fn a_person_sees_and_ends_their_sessions(store) {
        let rig = rig_with_anna(store).await;
        let phone = rig.anonymous().with("User-Agent", "Phone 1.0").sign_in("anna", PASSWORD).await.is_ok();
        let phone = rig.anonymous().with("Cookie", &cookie_in(&phone, "eggmail_session"));
        let (here, other) = (rig.signed_in("anna").await, rig.signed_in("anna").await);
        let listed = here.get(SESSIONS).await.is_ok();
        assert_eq!(listed.items().len(), 3);
        assert_eq!(listed.items().iter().filter(|session| session["isThisOne"] == json!(true)).count(), 1);
        let of_phone = listed.items().iter().find(|session| session["program"] == json!("Phone 1.0"));
        let of_phone = of_phone.expect("the session of the phone");
        assert_eq!((&of_phone["address"], &of_phone["signedInBy"]), (&json!("127.0.0.1"), &json!("password")));

        let id = of_phone["id"].as_str().expect("an id");
        rig.signed_in("alice").await.delete(&format!("{SESSIONS}/{id}")).await.is_problem(ErrorCode::NotFound);
        here.delete(&format!("{SESSIONS}/{id}")).await.has_no_content();
        phone.get("/api/v1/me").await.is_problem(ErrorCode::Unauthorized);
        other.get("/api/v1/me").await.is_ok();
        here.delete(SESSIONS).await.has_no_content();
        other.get("/api/v1/me").await.is_problem(ErrorCode::Unauthorized);
        assert_eq!(here.get(SESSIONS).await.is_ok().items().len(), 1);
    }
}

on_sqlite_store! {
    async fn a_second_step_is_changed_with_the_password_only(store) {
        let rig = rig_with_anna(store).await;
        let anna = rig.signed_in("anna").await;
        let secret = AuthenticatorSecret::generate().to_text();
        let app = |code: &str, password: Value| json!({ "secret": secret, "code": code, "password": password });
        let path = format!("{FACTORS}/authenticator-app");
        let code = rig.code_of(&secret);
        anna.post(&path, app(&code, Value::Null)).await.is_invalid(&["password"]);
        anna.post(&path, app(&code, json!("not my password"))).await.is_invalid(&["password"]);
        anna.post(&path, app("1", json!(PASSWORD))).await.is_invalid(&["code"]);
        let added = anna.post(&path, app(&code, json!(PASSWORD))).await.is_created();
        let second = json!({ "secret": secret, "code": rig.code_of(&secret), "password": PASSWORD });
        assert_eq!(anna.post(&path, second).await.is_created()["recoveryCodes"], Value::Null);
        assert_eq!(texts_of(anna.get(FACTORS).await.is_ok().items(), "kind"), ["authenticator_app"; 2]);

        let factor = format!("{FACTORS}/{}", added["factor"]["id"].as_str().expect("an id"));
        anna.delete(&factor).await.is_invalid(&["password"]);
        let confirmed = json!({ "password": PASSWORD }).to_string();
        rig.signed_in("alice").await.send_json(http::Method::DELETE, &factor, &confirmed).await
            .is_problem(ErrorCode::NotFound);
        anna.send_json(http::Method::DELETE, &factor, &confirmed).await.has_no_content();
        let foreign = format!("{FACTORS}/{}", ids::compact(ids::new_id()));
        anna.send_json(http::Method::DELETE, &foreign, &confirmed).await.is_problem(ErrorCode::NotFound);
    }

    async fn administrators_need_a_second_step_when_the_operator_asks(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:RequireSecondFactorForAdmins", "true")])).await;
        let root = rig.signed_in("root").await;
        root.get("/api/v1/admin/tenants").await.is_problem(ErrorCode::SecondFactorRequired);
        rig.signed_in("alice").await.get("/api/v1/domains").await.is_ok();
        rig.with_app("root").await;
        rig.signed_in("root").await.get("/api/v1/admin/tenants").await.is_ok();
    }

    async fn passkeys_need_a_public_address(store) {
        let rig = ApiRig::new(store).await;
        let start = rig.anonymous().post_nothing(&format!("{PASSKEY}/start")).await;
        has_reason(start, ErrorCode::Conflict, "no_public_url");
        let alice = rig.signed_in("alice").await;
        let start = alice.post_nothing(&format!("{FACTORS}/passkey/start")).await;
        has_reason(start, ErrorCode::Conflict, "no_public_url");
        assert_eq!(alice.get(FACTORS).await.is_ok()["hasPasskeys"], json!(false));
    }

    async fn every_sign_in_is_in_the_audit_log(store) {
        let rig = rig_with_anna(store).await;
        rig.anonymous().sign_in("anna", "a wrong password").await.is_problem(ErrorCode::Unauthorized);
        rig.pass(SECOND);
        rig.anonymous().sign_in("anna", PASSWORD).await.is_ok();
        let alice = rig.signed_in("alice").await;
        let entries = alice.get("/api/v1/audit?actor=anna").await.is_ok();
        assert_eq!(texts_of(entries.items(), "action"), ["sign-in", "sign-in.refused"]);
        assert_eq!(entries.items()[0]["address"], json!("127.0.0.1"));
        assert!(!entries.text().contains("a wrong password"));
    }
}
