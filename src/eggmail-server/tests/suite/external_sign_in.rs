use std::time::Duration;

use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::DashboardRole;
use http::{StatusCode, header};
use serde_json::{Value, json};
use url::form_urlencoded::byte_serialize;

use crate::api_rig::{Answer, ApiRig, Client, LOCKOUT, MAX_FAILED_SIGN_INS, with_settings};
use crate::fake_oidc_provider::{CLIENT_ID, CLIENT_SECRET, FakeOidcProvider};
use crate::stores::{MINUTE, TestStore};

const START: &str = "/api/v1/session/oidc";
const CALLBACK: &str = "/api/v1/session/oidc/callback";
const ANNA: &str = "subject-of-anna";

struct SignInRig {
    rig: ApiRig,
    provider: FakeOidcProvider,
}

impl SignInRig {
    async fn new(store: TestStore) -> Self {
        Self::with(store, &[]).await
    }

    async fn with(store: TestStore, settings: &[(&'static str, &'static str)]) -> Self {
        let provider = FakeOidcProvider::start(&store.clock).await;
        let issuer: &'static str = provider.issuer().leak();
        let own = [
            ("Oidc:Issuer", issuer),
            ("Oidc:ClientId", CLIENT_ID),
            ("Oidc:ClientSecret", CLIENT_SECRET),
            ("Oidc:Provider", "acme-id"),
            ("Oidc:DisplayName", "Acme ID"),
            ("Dashboard:PublicUrl", "https://mail.example.com/"),
        ];
        let rig = ApiRig::with(store, with_settings(&[&own[..], settings].concat())).await;
        rig.add_user("anna", DashboardRole::Member, Some(&rig.acme)).await;
        let rig = Self { rig, provider };
        rig.link("anna", ANNA).await;
        rig
    }

    async fn link(&self, user_name: &str, subject: &str) {
        let path = format!("/api/v1/admin/users/{}/external-logins/acme-id", self.rig.user(user_name).await.id);
        self.rig.signed_in("root").await.put(&path, json!({ "subject": subject })).await.is_ok();
    }

    async fn started(&self, page: &str) -> (Client, String) {
        let page: String = byte_serialize(page.as_bytes()).collect();
        let visitor = self.rig.anonymous();
        let answer = visitor.get(&format!("{START}?returnTo={page}")).await.has_status(StatusCode::FOUND);
        (visitor.with("Cookie", &cookie_in(&answer, "eggmail_sign_in")), location_of(&answer).to_owned())
    }

    async fn sign_in_as(&self, subject: &str) -> Answer {
        let (visitor, authorization) = self.started("/mail/").await;
        visitor.get(&format!("{CALLBACK}?{}", self.provider.approve(&authorization, subject))).await
    }

    async fn is_refused_as(&self, subject: &str, problem: &str) {
        self.sign_in_as(subject).await.sends_back_with(problem);
    }
}

pub(crate) fn location_of(answer: &Answer) -> &str {
    answer.header("Location").expect("the answer sends the browser on")
}

pub(crate) fn cookies_of(answer: &Answer) -> Vec<&str> {
    let cookies = answer.headers.get_all(header::SET_COOKIE).iter();
    cookies.map(|cookie| cookie.to_str().expect("a cookie is text")).collect()
}

pub(crate) fn cookie_in(answer: &Answer, name: &str) -> String {
    let cookies = cookies_of(answer);
    let cookie = cookies.iter().find(|cookie| cookie.starts_with(&format!("{name}=")));
    let cookie = cookie.unwrap_or_else(|| panic!("no {name} in {cookies:?}"));
    cookie.split(';').next().unwrap_or_default().to_owned()
}

impl Answer {
    #[track_caller]
    fn sends_back_with(self, problem: &str) {
        let answer = self.has_status(StatusCode::FOUND);
        assert_eq!(location_of(&answer), format!("/mail/?signInError={problem}"));
        assert!(!cookies_of(&answer).iter().any(|cookie| cookie.starts_with("eggmail_session=")));
    }
}

on_both_stores! {
    async fn a_linked_person_signs_in_and_lands_on_the_page_they_asked_for(store) {
        let rig = SignInRig::new(store).await;
        let (visitor, authorization) = rig.started("/mail/inbox?thread=5#reply").await;
        assert!(authorization.contains("redirect_uri=https%3A%2F%2Fmail.example.com%2Fapi%2Fv1%2Fsession%2Foidc"));
        let callback = format!("{CALLBACK}?{}", rig.provider.approve(&authorization, ANNA));
        let answer = visitor.get(&callback).await.has_status(StatusCode::FOUND);
        assert_eq!(location_of(&answer), "/mail/inbox?thread=5#reply");
        assert!(cookies_of(&answer).iter().any(|cookie| {
            cookie.starts_with("eggmail_sign_in=;") && cookie.ends_with("Max-Age=0")
        }));

        let anna = rig.rig.anonymous().with("Cookie", &cookie_in(&answer, "eggmail_session"));
        let me = anna.get("/api/v1/me").await.is_ok();
        assert_eq!((me.string("user"), me.string("role")), ("anna", "member"));
        assert_eq!((me.string("authenticatedBy"), me.string("tenantName")), ("session", "Acme Corp"));
        anna.get("/api/v1/messages").await.is_problem(ErrorCode::Forbidden);
    }

    async fn only_a_linked_subject_of_this_provider_counts(store) {
        let rig = SignInRig::new(store).await;
        rig.is_refused_as("somebody-else", "not_linked").await;
        rig.is_refused_as("SUBJECT-OF-ANNA", "not_linked").await;
        rig.is_refused_as("somebody.else@example.com", "not_linked").await;

        let bob = rig.rig.user("bob").await;
        let other_provider = format!("/api/v1/admin/users/{}/external-logins/another-id", bob.id);
        let root = rig.rig.signed_in("root").await;
        root.put(&other_provider, json!({ "subject": "subject-of-bob" })).await.is_ok();
        rig.is_refused_as("subject-of-bob", "not_linked").await;

        let anna = rig.rig.user("anna").await;
        root.delete(&format!("/api/v1/admin/users/{}/external-logins/acme-id", anna.id)).await.has_no_content();
        rig.is_refused_as(ANNA, "not_linked").await;
    }

    async fn a_disabled_person_and_a_suspended_tenant_stay_out(store) {
        let rig = SignInRig::new(store).await;
        rig.link("bob", "subject-of-bob").await;
        rig.rig.suspend(&rig.rig.globex).await;
        rig.is_refused_as("subject-of-bob", "disabled").await;

        let anna = format!("/api/v1/admin/users/{}", rig.rig.user("anna").await.id);
        rig.rig.signed_in("root").await.patch(&anna, json!({ "enabled": false })).await.is_ok();
        rig.is_refused_as(ANNA, "disabled").await;
    }
}

on_sqlite_store! {
    async fn a_sign_in_belongs_to_the_browser_that_started_it(store) {
        let rig = SignInRig::new(store).await;
        let (_victim, authorization) = rig.started("/mail/").await;
        let approved = rig.provider.approve(&authorization, ANNA);
        let (other, _) = rig.started("/mail/").await;
        for visitor in [other, rig.rig.anonymous(), rig.rig.anonymous().with("Cookie", "eggmail_sign_in=x.Lw")] {
            let answer = visitor.get(&format!("{CALLBACK}?{approved}")).await.has_status(StatusCode::FOUND);
            assert!(location_of(&answer).ends_with("?signInError=expired"), "{answer:?}");
        }

        assert_eq!(rig.provider.calls_of("/token"), 0);
    }

    async fn a_changed_state_or_issuer_is_refused_before_the_provider_is_asked(store) {
        let rig = SignInRig::new(store).await;
        let (visitor, authorization) = rig.started("/mail/").await;
        let approved = rig.provider.approve(&authorization, ANNA);
        let (code, state) = approved.split_once('&').expect("a code and a state");
        for query in [
            code.to_owned(),
            format!("{code}&state="),
            format!("{code}&{state}x"),
            format!("{approved}&iss=https%3A%2F%2Fevil.example"),
        ] {
            visitor.get(&format!("{CALLBACK}?{query}")).await.sends_back_with("expired");
        }

        assert_eq!(rig.provider.calls_of("/token"), 0);
        let issuer: String = byte_serialize(rig.provider.issuer().as_bytes()).collect();
        let answer = visitor.get(&format!("{CALLBACK}?{approved}&iss={issuer}")).await;
        assert_eq!(location_of(&answer), "/mail/");
    }

    async fn a_person_who_declines_comes_back_with_a_reason(store) {
        let rig = SignInRig::new(store).await;
        let (visitor, authorization) = rig.started("/mail/").await;
        let approved = rig.provider.approve(&authorization, ANNA);
        let state = approved.split('&').nth(1).expect("a state");
        visitor.get(&format!("{CALLBACK}?error=access_denied&{state}")).await.sends_back_with("declined");
    }

    async fn a_code_works_once(store) {
        let rig = SignInRig::new(store).await;
        let (visitor, authorization) = rig.started("/mail/").await;
        let callback = format!("{CALLBACK}?{}", rig.provider.approve(&authorization, ANNA));
        assert_eq!(location_of(&visitor.get(&callback).await), "/mail/");
        visitor.get(&callback).await.sends_back_with("refused");
        assert!(rig.rig.logged().iter().any(|line| line.starts_with("Warning api: ")), "{:?}", rig.rig.logged());
    }

    async fn a_token_that_is_not_for_this_sign_in_is_refused(store) {
        let rig = SignInRig::new(store).await;
        type Change = fn(&mut Value);
        let of_header: [(&str, Change); 4] = [
            ("no signature asked for", |header| header["alg"] = json!("none")),
            ("a shared secret", |header| header["alg"] = json!("HS256")),
            ("another kind of key", |header| header["alg"] = json!("RS256")),
            ("an unknown extension", |header| header["crit"] = json!(["exp"])),
        ];
        let of_claims: [(&str, Change); 12] = [
            ("another issuer", |claims| claims["iss"] = json!("https://evil.example")),
            ("another client", |claims| claims["aud"] = json!("other")),
            ("no client", |claims| claims["aud"] = json!([])),
            ("several clients", |claims| claims["aud"] = json!([CLIENT_ID, "other"])),
            ("another party", |claims| claims["azp"] = json!("other")),
            ("another nonce", |claims| claims["nonce"] = json!("other")),
            ("no nonce", |claims| claims["nonce"] = Value::Null),
            ("expired", |claims| claims["exp"] = json!(claims["iat"].as_i64().unwrap_or(0) - 60)),
            ("no end", |claims| claims["exp"] = Value::Null),
            ("not made yet", |claims| claims["iat"] = json!(claims["iat"].as_i64().unwrap_or(0) + 61)),
            ("nobody", |claims| claims["sub"] = json!("")),
            ("a number", |claims| claims["sub"] = json!(7)),
        ];
        let unchanged: Change = |_| {};
        let headers = of_header.map(|(name, change)| (name, change, unchanged));
        let claims = of_claims.map(|(name, change)| (name, unchanged, change));
        for (name, header, claims) in headers.into_iter().chain(claims) {
            rig.provider.writes_tokens_with(header, claims);
            let answer = rig.sign_in_as(ANNA).await;
            assert_eq!(location_of(&answer), "/mail/?signInError=refused", "{name}");
            rig.rig.clock.advance(LOCKOUT);
        }

        let for_several: Change = |claims| {
            claims["aud"] = json!([CLIENT_ID, "other"]);
            claims["azp"] = json!(CLIENT_ID);
        };
        rig.provider.writes_tokens_with(unchanged, for_several);
        assert_eq!(location_of(&rig.sign_in_as(ANNA).await), "/mail/");
    }

    async fn a_new_signing_key_is_fetched_and_an_unpublished_one_refused(store) {
        let rig = SignInRig::new(store).await;
        assert_eq!(location_of(&rig.sign_in_as(ANNA).await), "/mail/");
        rig.provider.starts_signing_with("second");
        rig.is_refused_as(ANNA, "refused").await;
        assert_eq!(rig.provider.calls_of("/keys"), 1);

        rig.rig.clock.advance(MINUTE);
        rig.is_refused_as(ANNA, "refused").await;
        assert_eq!(rig.provider.calls_of("/keys"), 2);

        rig.provider.publishes_its_key();
        rig.is_refused_as(ANNA, "refused").await;
        rig.rig.clock.advance(MINUTE);
        assert_eq!(location_of(&rig.sign_in_as(ANNA).await), "/mail/");
        assert_eq!(rig.provider.calls_of("/keys"), 3);

        rig.provider.starts_signing_with("second");
        rig.is_refused_as(ANNA, "refused").await;
    }

    async fn a_provider_that_is_down_is_asked_again_soon(store) {
        let rig = SignInRig::new(store).await;
        rig.provider.goes_down();
        for _ in 0..3 {
            let answer = rig.rig.anonymous().get(&format!("{START}?returnTo=/mail/")).await;
            answer.sends_back_with("unavailable");
        }

        assert_eq!(rig.provider.calls_of("/.well-known/openid-configuration"), 1);
        rig.provider.comes_back();
        rig.rig.clock.advance(Duration::from_secs(5));
        assert_eq!(location_of(&rig.sign_in_as(ANNA).await), "/mail/");

        rig.rig.clock.advance(Duration::from_secs(60 * 60));
        let (visitor, authorization) = rig.started("/mail/").await;
        let approved = rig.provider.approve(&authorization, ANNA);
        rig.provider.goes_down();
        visitor.get(&format!("{CALLBACK}?{approved}")).await.sends_back_with("unavailable");
        rig.rig.clock.advance(Duration::from_secs(60 * 60));
        rig.started("/mail/").await;
    }

    async fn a_description_that_cannot_be_trusted_is_not_used(store) {
        let rig = SignInRig::new(store).await;
        let changes: [fn(&mut Value); 4] = [
            |description| description["issuer"] = json!("https://evil.example"),
            |description| description["authorization_endpoint"] = json!("javascript:alert(1)"),
            |description| description["token_endpoint"] = json!("/token"),
            |description| description["jwks_uri"] = Value::Null,
        ];
        for change in changes {
            rig.provider.describes_itself_with(change);
            let answer = rig.rig.anonymous().get(&format!("{START}?returnTo=/mail/")).await;
            answer.sends_back_with("unavailable");
            rig.rig.clock.advance(Duration::from_secs(5));
        }

        assert_eq!(rig.provider.calls_of("/keys"), 0);
    }

    async fn the_secret_goes_where_the_provider_wants_it(store) {
        let rig = SignInRig::new(store).await;
        rig.provider.takes_the_secret_in_the_form();
        assert_eq!(location_of(&rig.sign_in_as(ANNA).await), "/mail/");
    }

    async fn guessing_codes_is_slowed_down_like_guessing_passwords(store) {
        let rig = SignInRig::new(store).await;
        for _ in 0..MAX_FAILED_SIGN_INS {
            let (visitor, authorization) = rig.started("/mail/").await;
            let approved = rig.provider.approve(&authorization, ANNA).replacen("code=", "code=guess-", 1);
            visitor.get(&format!("{CALLBACK}?{approved}")).await.sends_back_with("refused");
        }

        let asked = rig.provider.calls_of("/token");
        rig.is_refused_as(ANNA, "too_many_attempts").await;
        assert_eq!(rig.provider.calls_of("/token"), asked);
        rig.rig.clock.advance(LOCKOUT);
        assert_eq!(location_of(&rig.sign_in_as(ANNA).await), "/mail/");
    }

    async fn only_a_page_of_this_server_can_be_asked_for(store) {
        let rig = SignInRig::new(store).await;
        let visitor = rig.rig.anonymous();
        for page in [
            "https://evil.example/",
            "//evil.example/",
            "/\\evil.example/",
            "/\t/evil.example/",
            "/.//evil.example/",
            "/x/..//evil.example/",
            "javascript:alert(1)",
            "mail/",
            &format!("/{}", "x".repeat(2000)),
        ] {
            let asked: String = byte_serialize(page.as_bytes()).collect();
            visitor.get(&format!("{START}?returnTo={asked}")).await.is_invalid(&["returnTo"]);
        }

        let answer = visitor.get(START).await.has_status(StatusCode::FOUND);
        let visitor = visitor.with("Cookie", &cookie_in(&answer, "eggmail_sign_in"));
        let approved = rig.provider.approve(location_of(&answer), ANNA);
        assert_eq!(location_of(&visitor.get(&format!("{CALLBACK}?{approved}")).await), "/");
    }

    async fn the_cookie_of_an_attempt_lives_shortly_and_only_here(store) {
        let rig = SignInRig::new(store).await;
        for (visitor, is_secure) in [
            (rig.rig.anonymous(), false),
            (rig.rig.anonymous().over_https(), true),
            (rig.rig.anonymous().at_address("192.0.2.7"), true),
        ] {
            let answer = visitor.get(START).await.has_status(StatusCode::FOUND);
            let cookies = cookies_of(&answer);
            let attributes: Vec<_> = cookies[0].split("; ").skip(1).collect();
            let expected = ["Path=/api/v1/session/oidc", "HttpOnly", "SameSite=Lax", "Secure", "Max-Age=600"];
            let expected: Vec<_> = expected.into_iter().filter(|name| is_secure || *name != "Secure").collect();
            assert_eq!((cookies.len(), attributes), (1, expected));
        }
    }

    async fn a_sign_in_replaces_the_session_of_the_browser(store) {
        let rig = SignInRig::new(store).await;
        let old = cookie_in(&rig.sign_in_as(ANNA).await, "eggmail_session");
        let (visitor, authorization) = rig.started("/mail/").await;
        let both = format!("{}; {old}", visitor.cookie());
        let callback = format!("{CALLBACK}?{}", rig.provider.approve(&authorization, ANNA));
        assert_eq!(location_of(&visitor.with("Cookie", &both).get(&callback).await), "/mail/");
        rig.rig.anonymous().with("Cookie", &old).get("/api/v1/me").await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_person_can_ask_to_stay_signed_in(store) {
        let rig = SignInRig::new(store).await;
        for (query, is_kept) in [("", false), ("&remember=false", false), ("&remember=true", true)] {
            let start = format!("{START}?returnTo=/mail/{query}");
            let started = rig.rig.anonymous().get(&start).await.has_status(StatusCode::FOUND);
            let visitor = rig.rig.anonymous().with("Cookie", &cookie_in(&started, "eggmail_sign_in"));
            let callback = format!("{CALLBACK}?{}", rig.provider.approve(location_of(&started), ANNA));
            let answer = visitor.get(&callback).await.has_status(StatusCode::FOUND);
            let cookies = cookies_of(&answer);
            let session = cookies.iter().find(|cookie| cookie.starts_with("eggmail_session="));
            let session = session.expect("the person is signed in");
            assert_eq!(session.ends_with("; Max-Age=2592000"), is_kept, "{session}");
        }

        rig.rig.anonymous().get(&format!("{START}?remember=maybe")).await.is_invalid(&["remember"]);
    }

    async fn the_capabilities_tell_the_sign_in_page_about_the_provider(store) {
        let rig = SignInRig::new(store).await;
        let capabilities = rig.rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        assert_eq!(capabilities["externalSignIn"], json!({ "provider": "acme-id", "displayName": "Acme ID" }));
    }

    async fn without_a_provider_there_is_nothing_to_sign_in_with(store) {
        let rig = ApiRig::new(store).await;
        let visitor = rig.anonymous();
        assert_eq!(visitor.get("/api/v1/capabilities").await.is_ok()["externalSignIn"], Value::Null);
        visitor.get(START).await.is_problem(ErrorCode::NotFound);
        let returned = visitor.get(CALLBACK).await.has_status(StatusCode::FOUND);
        assert_eq!(location_of(&returned), "/?signInError=expired");
    }
}
