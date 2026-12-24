use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::imports::microsoft::MicrosoftEndpoints;
use eggmail_server::oidc::challenge_of;
use eggmail_storage::records::{MailFolderRole, MailboxPermission};
use eggmail_testkit::{AccountFolder, AccountMessage, FakeMailAccount, LoopbackHttp, ReceivedCall, http_response};
use http::StatusCode;
use serde_json::{Value, json};
use url::Url;
use url::form_urlencoded::parse;

use crate::api_mail::{MailRig, has_reason, letter};
use crate::api_rig::{Answer, ApiSetup, with_settings};
use crate::external_sign_in::{cookie_in, cookies_of, location_of};
use crate::stores::{MINUTE, SECOND, TestStore};

const CALLBACK: &str = "/api/v1/mail/imports/microsoft/callback";
const PUBLIC_CALLBACK: &str = "https://mail.example.com/api/v1/mail/imports/microsoft/callback";
const LAN: &str = "lan@outlook.example";
const TIME_TO_SIGN_IN: Duration = MINUTE.saturating_mul(10);
const SETTINGS: [(&str, &str); 4] = [
    ("Import:AllowedNetworks", "127.0.0.0/8"),
    ("Import:Microsoft:ClientId", "app-id"),
    ("Import:Microsoft:ClientSecret", "a+secret&more"),
    ("Dashboard:PublicUrl", "https://mail.example.com"),
];

#[derive(Default)]
struct Provider {
    user_name: String,
    nonce: String,
    challenge: String,
    is_down: bool,
}

struct MicrosoftRig {
    mail: MailRig,
    account: FakeMailAccount,
    provider: Arc<Mutex<Provider>>,
    _http: LoopbackHttp,
}

struct Attempt {
    cookie: String,
    state: String,
}

impl Deref for MicrosoftRig {
    type Target = MailRig;

    fn deref(&self) -> &MailRig {
        &self.mail
    }
}

fn locked(provider: &Mutex<Provider>) -> MutexGuard<'_, Provider> {
    provider.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Provider {
    fn answer(&self, call: &ReceivedCall) -> String {
        if self.is_down {
            return http_response(503, "down");
        }

        let form: HashMap<String, String> = parse(&call.body).into_owned().collect();
        let sent = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
        assert_eq!((sent("client_id"), sent("client_secret")), ("app-id", "a+secret&more"));
        let is_granted = match sent("grant_type") {
            "authorization_code" => {
                sent("code") == "good"
                    && sent("redirect_uri") == PUBLIC_CALLBACK
                    && challenge_of(sent("code_verifier")) == self.challenge
            }
            "refresh_token" => sent("refresh_token") == "refresh-1",
            other => panic!("the server asked for {other}"),
        };
        if !is_granted {
            return http_response(400, r#"{"error":"invalid_grant"}"#);
        }

        let claims = json!({ "nonce": self.nonce, "preferred_username": self.user_name });
        let tokens = json!({
            "access_token": "access-1",
            "refresh_token": "refresh-1",
            "id_token": format!("e30.{}.c2ln", URL_SAFE_NO_PAD.encode(claims.to_string())),
        });
        http_response(200, &tokens.to_string())
    }
}

impl MicrosoftRig {
    async fn new(store: TestStore) -> Self {
        let message = AccountMessage::new(1, "", &letter("one", "text"));
        let account = FakeMailAccount::start(vec![AccountFolder::new("INBOX", "", vec![message])]).await;
        let sign_in = STANDARD.encode(format!("user={LAN}\x01auth=Bearer access-1\x01\x01"));
        account.accept_only(&format!("AUTHENTICATE XOAUTH2 {sign_in}"));
        let provider = Arc::new(Mutex::new(Provider { user_name: LAN.to_owned(), ..Provider::default() }));
        let answering = Arc::clone(&provider);
        let http = LoopbackHttp::answering_with(move |call| Some(locked(&answering).answer(call))).await;
        let endpoint = |path: &str| http.url(path).parse::<Url>().expect("an address");
        let microsoft = MicrosoftEndpoints {
            authorization: endpoint("/authorize"),
            token: endpoint("/token"),
            mail_host: "localhost".to_owned(),
            mail_port: account.address.port(),
        };
        let setup = ApiSetup { microsoft: Some(microsoft), ..with_settings(&SETTINGS) };
        Self { mail: MailRig::with(store, setup).await, account, provider, _http: http }
    }

    async fn attempt(&self, request: Value) -> Attempt {
        let answer = self.post("/imports/microsoft", request).await.is_ok();
        let url: Url = answer.string("authorizationUrl").parse().expect("the address of the provider");
        let asked: HashMap<String, String> = url.query_pairs().into_owned().collect();
        assert_eq!((asked["client_id"].as_str(), asked["redirect_uri"].as_str()), ("app-id", PUBLIC_CALLBACK));
        assert!(asked["scope"].contains("offline_access") && asked["scope"].contains("IMAP.AccessAsUser.All"));
        let mut provider = locked(&self.provider);
        (provider.nonce, provider.challenge) = (asked["nonce"].clone(), asked["code_challenge"].clone());
        Attempt { cookie: cookie_in(&answer, "eggmail_mail_import"), state: asked["state"].clone() }
    }

    async fn come_back(&self, attempt: &Attempt, query: &str) -> String {
        let visitor = self.anonymous().with("Cookie", &attempt.cookie);
        let answer = visitor.get(&format!("{CALLBACK}?{query}")).await.has_status(StatusCode::FOUND);
        let is_forgotten = |cookie: &&str| cookie.starts_with("eggmail_mail_import=;") && cookie.ends_with("Max-Age=0");
        assert!(cookies_of(&answer).iter().any(is_forgotten));
        location_of(&answer).to_owned()
    }

    async fn approved(&self, attempt: &Attempt) -> String {
        self.come_back(attempt, &format!("code=good&state={}", attempt.state)).await
    }

    async fn imported(&self) -> String {
        let location = self.approved(&self.attempt(json!({})).await).await;
        location.strip_prefix("/mail/?import=").unwrap_or_else(|| panic!("no import: {location}")).to_owned()
    }

    async fn state_of(&self, id: &str) -> Answer {
        self.get(&format!("/imports/{id}")).await.is_ok()
    }

    async fn work(&self) {
        assert!(self.server.api.imports.run_once("worker").await.expect("the state of the import is saved"));
    }
}

on_both_stores! {
    async fn a_microsoft_account_is_copied_without_its_password(store) {
        let rig = MicrosoftRig::new(store).await;
        let capabilities = rig.anna.get("/api/v1/capabilities").await.is_ok();
        assert_eq!(capabilities["mailImport"]["sources"], json!(["imap", "microsoft", "file"]));
        let attempt = rig.attempt(json!({ "returnTo": "/mail/settings?tab=import" })).await;
        let location = rig.approved(&attempt).await;
        let id = location.strip_prefix("/mail/settings?tab=import&import=").expect("the import is named");
        let import = rig.state_of(id).await;
        assert_eq!((import.string("source"), import.string("name")), ("microsoft", LAN));
        assert_eq!(import.string("state"), "pending");
        rig.work().await;
        let import = rig.state_of(id).await;
        assert_eq!((import.string("state"), &import["copiedMessages"]), ("completed", &json!(1)));
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 1);
        assert!(!rig.logged().iter().any(|line| line.contains("refresh-1") || line.contains("access-1")));
    }

    async fn a_sign_in_that_did_not_work_out_says_why(store) {
        let rig = MicrosoftRig::new(store).await;
        let attempt = rig.attempt(json!({})).await;
        let state = &attempt.state;
        for (query, problem) in [
            (format!("error=access_denied&state={state}"), "declined"),
            (format!("code=bad&state={state}"), "refused"),
            ("code=good&state=another".to_owned(), "expired"),
            ("code=good".to_owned(), "expired"),
        ] {
            assert_eq!(rig.come_back(&attempt, &query).await, format!("/mail/?importError={problem}"), "{query}");
        }

        let stranger = Attempt { cookie: "eggmail_mail_import=forged".to_owned(), state: state.clone() };
        assert_eq!(rig.approved(&stranger).await, "/mail/?importError=expired");
        locked(&rig.provider).is_down = true;
        assert_eq!(rig.approved(&attempt).await, "/mail/?importError=unavailable");
        locked(&rig.provider).is_down = false;
        locked(&rig.provider).nonce = "of another attempt".to_owned();
        assert_eq!(rig.approved(&attempt).await, "/mail/?importError=refused");

        let late = rig.attempt(json!({})).await;
        rig.pass(TIME_TO_SIGN_IN + SECOND);
        assert_eq!(rig.approved(&late).await, "/mail/?importError=expired");
        assert!(rig.get("/imports").await.is_ok().items().is_empty());
    }

    async fn what_a_person_may_do_is_checked_again_when_they_come_back(store) {
        let rig = MicrosoftRig::new(store).await;
        let attempt = rig.attempt(json!({})).await;
        rig.account.accept_only("nobody");
        assert_eq!(rig.approved(&attempt).await, "/mail/?importError=sign_in_refused");
        rig.permit(&rig.user("anna").await, &rig.mailbox, MailboxPermission::Read).await;
        assert_eq!(rig.approved(&attempt).await, "/mail/?importError=permission_missing");
        assert!(rig.get("/imports").await.is_ok().items().is_empty());
    }

    async fn an_import_runs_again_after_signing_in_to_the_same_account(store) {
        let rig = MicrosoftRig::new(store).await;
        let id = rig.imported().await;
        rig.work().await;
        let again = rig.post(&format!("/imports/{id}/run-again"), json!({ "password": "secret" })).await;
        has_reason(again, ErrorCode::Conflict, "microsoft_sign_in_needed");

        let attempt = rig.attempt(json!({ "importId": id })).await;
        assert_eq!(rig.approved(&attempt).await, format!("/mail/?import={id}"));
        assert_eq!(rig.approved(&attempt).await, "/mail/?importError=import_state");
        rig.work().await;
        assert_eq!(rig.state_of(&id).await["copiedMessages"], 1);

        let other = "ben@outlook.example";
        let sign_in = STANDARD.encode(format!("user={other}\x01auth=Bearer access-1\x01\x01"));
        rig.account.accept_only(&format!("AUTHENTICATE XOAUTH2 {sign_in}"));
        locked(&rig.provider).user_name = other.to_owned();
        let attempt = rig.attempt(json!({ "importId": id })).await;
        assert_eq!(rig.approved(&attempt).await, "/mail/?importError=another_account");
    }

    async fn a_request_leads_nowhere_else(store) {
        let rig = MicrosoftRig::new(store).await;
        for page in ["https://evil.example/", "//evil.example/", "mail"] {
            rig.post("/imports/microsoft", json!({ "returnTo": page })).await.is_invalid(&["returnTo"]);
        }

        let unknown = json!({ "importId": "00000000000000000000000000000001" });
        rig.post("/imports/microsoft", unknown).await.is_problem(ErrorCode::NotFound);
    }

    async fn microsoft_is_not_offered_until_it_is_set_up(store) {
        let rig = MailRig::new(store).await;
        rig.post("/imports/microsoft", json!({})).await.is_problem(ErrorCode::NotFound);
        rig.anonymous().get(CALLBACK).await.is_problem(ErrorCode::NotFound);
        let capabilities = rig.anna.get("/api/v1/capabilities").await.is_ok();
        assert_eq!(capabilities["mailImport"], json!({ "sources": ["imap", "file"], "partBytes": 26_279_936 }));
    }
}
