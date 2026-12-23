use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_testkit::{LocalhostTls, LoopbackHttp, ReceivedCall, http_response};
use http::{Method, Response, StatusCode, header};
use rmcp::transport::auth::{
    AuthorizationManager, AuthorizationRequest, OAuthHttpClient, OAuthHttpClientFuture, OAuthHttpRequest, OAuthState,
};
use serde_json::{Value, json};
use url::{Url, form_urlencoded};

use crate::agent_rig::{AGENTS, MCP, SITE, with_members};
use crate::api_mail::{ANNA, MailRig, OWN_MAILBOXES, has_reason};
use crate::api_rig::{Answer, ApiSetup, Client, with_settings};
use crate::external_sign_in::location_of;
use crate::stores::{DAY, HOUR, MINUTE, SECOND, only};

const CONSENT: &str = "/api/v1/mail/agent-consent";
const AUTHORIZE: &str = "/oauth/authorize";
const TOKEN: &str = "/oauth/token";
const REGISTER: &str = "/oauth/register";
const REVOKE: &str = "/oauth/revoke";
const FORM: Option<&str> = Some("application/x-www-form-urlencoded");
const RETURNS_TO: &str = "http://127.0.0.1:43110/callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

struct InProcess(Client);

impl OAuthHttpClient for InProcess {
    fn execute(&self, request: OAuthHttpRequest) -> OAuthHttpClientFuture<'_> {
        let client = self.0.clone();
        Box::pin(async move {
            let (parts, body) = request.request.into_parts();
            assert_eq!(parts.uri.authority().map(ToString::to_string).as_deref(), Some("mail.example.com"));
            let path = parts.uri.path_and_query().expect("an address with a path").to_string();
            let content_type = parts.headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
            let answer = client.send(parts.method, &path, content_type, Bytes::from(body)).await;
            let mut response = Response::new(answer.body.to_vec());
            *response.status_mut() = answer.status;
            *response.headers_mut() = answer.headers;
            Ok(response)
        })
    }
}

struct Tokens {
    access: String,
    refresh: String,
}

impl Tokens {
    #[track_caller]
    fn of(answer: Answer) -> Self {
        let answer = answer.is_ok();
        assert_eq!((answer.string("token_type"), &answer["expires_in"]), ("Bearer", &json!(3600)));
        assert_eq!(answer.header("Cache-Control"), Some("no-store"));
        let (access, refresh) = (answer.string("access_token"), answer.string("refresh_token"));
        assert!(access.starts_with("egmo_") && refresh.starts_with("egmr_"));
        Self { access: access.to_owned(), refresh: refresh.to_owned() }
    }
}

fn query_of(parameters: &[(&str, &str)]) -> String {
    form_urlencoded::Serializer::new(String::new()).extend_pairs(parameters).finish()
}

fn changed<'p>(parameters: &[(&'p str, &'p str)], name: &str, value: Option<&'p str>) -> Vec<(&'p str, &'p str)> {
    let mut parameters = parameters.to_vec();
    parameters.retain(|(known, _)| *known != name || value.is_some());
    for parameter in &mut parameters {
        if parameter.0 == name {
            parameter.1 = value.unwrap_or_default();
        }
    }

    parameters
}

fn question(client_id: &str) -> [(&str, &str); 7] {
    [
        ("response_type", "code"),
        ("client_id", client_id),
        ("redirect_uri", RETURNS_TO),
        ("code_challenge", CHALLENGE),
        ("code_challenge_method", "S256"),
        ("resource", "https://mail.example.com/mcp"),
        ("state", "s 1&x"),
    ]
}

fn code_exchange<'p>(client_id: &'p str, code: &'p str) -> [(&'p str, &'p str); 6] {
    [
        ("grant_type", "authorization_code"),
        ("client_id", client_id),
        ("code", code),
        ("redirect_uri", RETURNS_TO),
        ("code_verifier", VERIFIER),
        ("resource", "https://mail.example.com/mcp"),
    ]
}

fn refresh<'p>(client_id: &'p str, token: &'p str) -> [(&'p str, &'p str); 3] {
    [("grant_type", "refresh_token"), ("client_id", client_id), ("refresh_token", token)]
}

fn returned(address: &str, name: &str) -> Option<String> {
    let address = Url::parse(address).expect("the return address is an address");
    address.query_pairs().find(|(known, _)| known == name).map(|(_, value)| value.into_owned())
}

#[track_caller]
fn is_oauth_error(answer: &Answer, error: &str) {
    assert_eq!((answer.status, &answer["error"]), (StatusCode::BAD_REQUEST, &json!(error)), "{}", answer.text());
    assert!(answer["error_description"].is_string() && answer.header("Cache-Control") == Some("no-store"));
}

impl MailRig {
    async fn oauth_form(&self, path: &str, parameters: &[(&str, &str)]) -> Answer {
        self.anonymous().send(Method::POST, path, FORM, query_of(parameters).into()).await
    }

    async fn registered_application(&self) -> String {
        let metadata = json!({ "client_name": "Desk\u{202e} assistant", "redirect_uris": [RETURNS_TO] });
        let answer = self.anonymous().post(REGISTER, metadata).await;
        assert_eq!((answer.status, &answer["redirect_uris"]), (StatusCode::CREATED, &json!([RETURNS_TO])));
        assert!(answer.string("client_id").starts_with("egmc_"));
        answer.string("client_id").to_owned()
    }

    async fn decision(&self, query: &str, decision: Value) -> String {
        let answer = self.anna.post(&format!("{CONSENT}?{query}"), decision).await.is_ok();
        answer.string("redirectTo").to_owned()
    }

    async fn agreed_code(&self, client_id: &str, members: Value) -> String {
        let decision = json!({ "decision": "allow", "grant": self.grant(members) });
        let address = self.decision(&query_of(&question(client_id)), decision).await;
        assert!(address.starts_with(RETURNS_TO), "{address}");
        assert_eq!(returned(&address, "state").as_deref(), Some("s 1&x"));
        assert_eq!(returned(&address, "iss").as_deref(), Some(SITE));
        returned(&address, "code").expect("the address brings a code")
    }

    async fn first_tokens(&self, client_id: &str, members: Value) -> Tokens {
        let code = self.agreed_code(client_id, members).await;
        Tokens::of(self.oauth_form(TOKEN, &code_exchange(client_id, &code)).await)
    }

    async fn refreshed(&self, client_id: &str, token: &str) -> Answer {
        self.oauth_form(TOKEN, &refresh(client_id, token)).await
    }

    fn with_token(&self, token: &str) -> Client {
        self.anonymous().with_key(token)
    }

    async fn connected_through_a_library(
        &self,
        request: AuthorizationRequest,
        members: Value,
    ) -> (AuthorizationManager, Answer) {
        let refused = self.anonymous().ask_mcp("tools/list", json!({})).await.is_problem(ErrorCode::Unauthorized);
        let challenge = refused.header("WWW-Authenticate").expect("the answer says where to sign in");
        let http = Arc::new(InProcess(self.anonymous()));
        let state = OAuthState::new_with_oauth_http_client(format!("{SITE}{MCP}"), http).await;
        let mut state = state.expect("the library starts");
        state.start_authorization(request.with_challenge(challenge)).await.expect("the server describes itself");
        let address = state.get_authorization_url().await.expect("the library knows where to sign in");
        let path = address.strip_prefix(SITE).expect("an address of this server");
        let answer = self.anonymous().get(path).await;
        assert_eq!(answer.status, StatusCode::FOUND, "{}", answer.text());
        let query = location_of(&answer).strip_prefix("/mail/connect-ai?").expect("the webmail asks the person");
        let shown = self.anna.get(&format!("{CONSENT}?{query}")).await.is_ok();
        let decision = json!({ "decision": "allow", "grant": self.grant(members) });
        let returns_to = self.decision(query, decision).await;
        state.handle_callback_url(&returns_to).await.expect("the library gets its tokens");
        (state.into_authorization_manager().expect("the library is signed in"), shown)
    }
}

on_both_stores! {
    async fn an_application_registers_and_does_what_the_person_allowed(store) {
        let rig = MailRig::with_agents(store).await;
        let request = AuthorizationRequest::new(RETURNS_TO).with_client_name("Desk assistant");
        let (library, shown) = rig.connected_through_a_library(request, json!({ "canDraft": true })).await;
        let client = &shown["client"];
        assert_eq!((&client["name"], &client["isVerified"]), (&json!("Desk assistant"), &json!(false)));
        assert_eq!((&client["host"], &shown["returnsTo"]), (&Value::Null, &json!(RETURNS_TO)));
        let mailbox = json!({
            "id": ids::compact(rig.mailbox.id),
            "address": ANNA,
            "displayName": "Anna Ngô",
            "permission": "manage",
        });
        assert_eq!(shown["mailboxes"], json!([mailbox]));

        let first = library.get_access_token().await.expect("the library holds a token");
        let tools = rig.with_token(&first).tool_names().await;
        assert!(tools.contains(&"create_draft".to_owned()) && !tools.contains(&"send_message".to_owned()));
        library.refresh_token().await.expect("the library renews its token");
        let second = library.get_access_token().await.expect("the library holds a token");
        assert_ne!(second, first);
        assert_eq!(rig.with_token(&second).tool_names().await, tools);
        let connection = only(rig.anna.get(AGENTS).await.is_ok().items().to_vec());
        assert_eq!((&connection["client"], &connection["name"]), (client, &json!("Assistant")));
    }

    async fn an_application_can_be_known_by_the_address_of_its_description(store) {
        let rig = MailRig::with_agents(store).await;
        let describe = |call: &ReceivedCall| {
            let host = call.header("host").unwrap_or_default();
            let path = call.request_line.split(' ').nth(1).unwrap_or_default();
            let described = if path == "/lies.json" { "/other.json" } else { path };
            let description = json!({
                "client_id": format!("https://{host}{described}"),
                "client_name": "Desk assistant",
                "redirect_uris": [RETURNS_TO],
            });
            Some(http_response(200, &description.to_string()))
        };
        let site = LoopbackHttp::encrypted_with(LocalhostTls::shared(), describe).await;
        let address = format!("https://localhost:{}", site.address.port());
        let id = format!("{address}/app.json");
        let request = AuthorizationRequest::new(RETURNS_TO).with_client_metadata_url(&id);
        let (library, shown) = rig.connected_through_a_library(request, json!({})).await;
        let expected = json!({ "id": id, "name": "Desk assistant", "host": "localhost", "isVerified": true });
        assert_eq!(shown["client"], expected);
        assert!(library.get_access_token().await.is_ok());
        assert_eq!(site.call_count(), 1, "the description is kept");

        let consent = format!("{CONSENT}?{}", query_of(&question(&id)));
        rig.clock.advance(HOUR);
        rig.anna.get(&consent).await.is_ok();
        assert_eq!(site.call_count(), 2, "the description is read again after an hour");
        for (id, problem) in [
            (format!("{address}/lies.json"), "client_unavailable"),
            (format!("{address}/"), "unknown_client"),
            (format!("{address}/app.json#x"), "unknown_client"),
            (address.replace("https", "http") + "/app.json", "unknown_client"),
        ] {
            let asked = rig.anna.get(&format!("{CONSENT}?{}", query_of(&question(&id)))).await;
            has_reason(asked.is_invalid(&["$"]), ErrorCode::ValidationFailed, problem);
        }

        drop(site);
        rig.clock.advance(HOUR);
        rig.anna.get(&consent).await.is_ok();
    }

    async fn a_code_opens_one_connection_for_whoever_asked(store) {
        let rig = MailRig::with_agents(store).await;
        let (client, other) = (rig.registered_application().await, rig.registered_application().await);
        for (name, wrong) in [
            ("code_verifier", "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXx"),
            ("redirect_uri", "http://127.0.0.1:43111/callback"),
            ("client_id", other.as_str()),
            ("code", "egmr_unknown"),
        ] {
            let code = rig.agreed_code(&client, json!({})).await;
            let asked = code_exchange(&client, &code);
            is_oauth_error(&rig.oauth_form(TOKEN, &changed(&asked, name, Some(wrong))).await, "invalid_grant");
            if name != "code" {
                is_oauth_error(&rig.oauth_form(TOKEN, &asked).await, "invalid_grant");
            }
        }

        let code = rig.agreed_code(&client, json!({})).await;
        let asked = code_exchange(&client, &code);
        for name in ["code_verifier", "redirect_uri", "client_id", "code", "grant_type"] {
            is_oauth_error(&rig.oauth_form(TOKEN, &changed(&asked, name, None)).await, "invalid_request");
        }

        let elsewhere = changed(&asked, "resource", Some("https://other.example/mcp"));
        is_oauth_error(&rig.oauth_form(TOKEN, &elsewhere).await, "invalid_target");
        let by_password = changed(&asked, "grant_type", Some("password"));
        is_oauth_error(&rig.oauth_form(TOKEN, &by_password).await, "unsupported_grant_type");
        assert!(rig.anna.get(AGENTS).await.is_ok().items().is_empty(), "an unfinished connection is not shown");
        let tokens = Tokens::of(rig.oauth_form(TOKEN, &asked).await);
        is_oauth_error(&rig.oauth_form(TOKEN, &asked).await, "invalid_grant");
        assert_eq!(rig.with_token(&tokens.access).tool_names().await.len(), 5);
        assert_eq!(rig.anna.get(AGENTS).await.is_ok().items().len(), 1);

        let late = rig.agreed_code(&client, json!({})).await;
        rig.clock.advance(5 * MINUTE);
        is_oauth_error(&rig.oauth_form(TOKEN, &code_exchange(&client, &late)).await, "invalid_grant");
    }

    async fn a_refresh_token_is_replaced_whenever_it_is_used(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let first = rig.first_tokens(&client, json!({})).await;
        rig.clock.advance(HOUR);
        rig.with_token(&first.access).is_no_agent().await;
        let second = Tokens::of(rig.refreshed(&client, &first.refresh).await);
        assert_ne!(second.refresh, first.refresh);
        rig.clock.advance(MINUTE);
        let repeated = Tokens::of(rig.refreshed(&client, &first.refresh).await);
        assert_eq!(repeated.refresh, second.refresh, "an answer that got lost is given again");
        let third = Tokens::of(rig.refreshed(&client, &second.refresh).await);
        assert_eq!(rig.with_token(&third.access).tool_names().await.len(), 5);
        is_oauth_error(&rig.refreshed("egmc_other", &third.refresh).await, "invalid_grant");
        Tokens::of(rig.refreshed(&client, &third.refresh).await);
    }

    async fn a_refresh_token_used_again_later_ends_the_connection(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let stolen = rig.first_tokens(&client, json!({})).await;
        let current = Tokens::of(rig.refreshed(&client, &stolen.refresh).await);
        rig.clock.advance(MINUTE + SECOND);
        is_oauth_error(&rig.refreshed(&client, &stolen.refresh).await, "invalid_grant");
        rig.with_token(&current.access).is_no_agent().await;
        is_oauth_error(&rig.refreshed(&client, &current.refresh).await, "invalid_grant");
        assert!(rig.anna.get(AGENTS).await.is_ok().items().is_empty());
        let logged = rig.logged();
        assert!(logged.iter().any(|line| line.contains("a refresh token that had been used before")), "{logged:?}");
        assert!(!logged.iter().any(|line| line.contains(&stolen.refresh)), "a token never reaches the log");
    }

    async fn a_connection_nobody_uses_ends_after_ninety_days(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let tokens = rig.first_tokens(&client, json!({})).await;
        rig.clock.advance(90 * DAY);
        let tokens = Tokens::of(rig.refreshed(&client, &tokens.refresh).await);
        rig.clock.advance(90 * DAY + SECOND);
        is_oauth_error(&rig.refreshed(&client, &tokens.refresh).await, "invalid_grant");
    }

    async fn an_application_can_sign_out(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let tokens = rig.first_tokens(&client, json!({})).await;
        for token in ["", "unknown", "egmr_AAAAAAAA_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"] {
            let answer = rig.oauth_form(REVOKE, &[("token", token)]).await;
            let expected = if token.is_empty() { StatusCode::BAD_REQUEST } else { StatusCode::OK };
            assert_eq!(answer.status, expected, "{token}");
        }

        rig.oauth_form(REVOKE, &[("token", &tokens.access)]).await.is_ok();
        rig.with_token(&tokens.access).is_no_agent().await;
        let tokens = Tokens::of(rig.refreshed(&client, &tokens.refresh).await);
        rig.oauth_form(REVOKE, &[("token", &tokens.refresh), ("token_type_hint", "refresh_token")]).await.is_ok();
        rig.with_token(&tokens.access).is_no_agent().await;
        is_oauth_error(&rig.refreshed(&client, &tokens.refresh).await, "invalid_grant");
        assert!(rig.anna.get(AGENTS).await.is_ok().items().is_empty());
    }

    async fn the_person_can_say_no(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let address = rig.decision(&query_of(&question(&client)), json!({ "decision": "deny" })).await;
        assert_eq!(returned(&address, "error").as_deref(), Some("access_denied"));
        assert_eq!(returned(&address, "state").as_deref(), Some("s 1&x"));
        assert_eq!((returned(&address, "iss").as_deref(), returned(&address, "code")), (Some(SITE), None));
        assert!(rig.anna.get(AGENTS).await.is_ok().items().is_empty());
    }
}

on_sqlite_store! {
    async fn a_question_in_doubt_stays_on_this_server(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let asked = question(&client);
        let long = "x".repeat(6000);
        for (name, value, problem) in [
            ("client_id", None, "unknown_client"),
            ("client_id", Some("egmc_unknown"), "unknown_client"),
            ("client_id", Some("javascript:alert(1)"), "unknown_client"),
            ("redirect_uri", None, "unknown_return_address"),
            ("redirect_uri", Some("https://evil.example/callback"), "unknown_return_address"),
            ("redirect_uri", Some("http://127.0.0.1:43110/callback/../x"), "unknown_return_address"),
            ("redirect_uri", Some("http://127.0.0.1:43110/callback#x"), "unknown_return_address"),
            ("redirect_uri", Some("http://127.0.0.1.evil.example/callback"), "unknown_return_address"),
            ("response_type", Some("token"), "invalid_request"),
            ("code_challenge", None, "invalid_request"),
            ("code_challenge", Some("short"), "invalid_request"),
            ("code_challenge_method", Some("plain"), "invalid_request"),
            ("code_challenge_method", None, "invalid_request"),
            ("resource", Some("https://other.example/mcp"), "invalid_request"),
            ("state", Some(long.as_str()), "invalid_request"),
        ] {
            let query = query_of(&changed(&asked, name, value));
            let sent = rig.anonymous().get(&format!("{AUTHORIZE}?{query}")).await;
            let expected = format!("/mail/connect-ai?problem={problem}");
            assert_eq!((sent.status, location_of(&sent)), (StatusCode::FOUND, expected.as_str()), "{name} {value:?}");
            let shown = rig.anna.get(&format!("{CONSENT}?{query}")).await.is_invalid(&["$"]);
            assert_eq!(shown.string("reason"), problem);
        }

        let another_port = query_of(&changed(&asked, "redirect_uri", Some("http://127.0.0.1:50999/callback")));
        rig.anna.get(&format!("{CONSENT}?{another_port}")).await.is_ok();
        let without_resource = query_of(&changed(&asked, "resource", None));
        rig.anna.get(&format!("{CONSENT}?{without_resource}")).await.is_ok();
    }

    async fn only_the_signed_in_person_decides(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let path = format!("{CONSENT}?{}", query_of(&question(&client)));
        let decision = json!({ "decision": "allow", "grant": rig.grant(json!({})) });
        rig.anonymous().post(&path, decision.clone()).await.is_problem(ErrorCode::Unauthorized);
        rig.anna.clone().without_csrf_token().post(&path, decision.clone()).await.is_problem(ErrorCode::Forbidden);
        let app = rig.token_of("anna").await;
        has_reason(app.get(&path).await, ErrorCode::Forbidden, "sign_in_required");
        has_reason(app.post(&path, decision.clone()).await, ErrorCode::Forbidden, "sign_in_required");
        rig.anna.post(&path, json!({ "decision": "maybe" })).await.is_invalid(&["decision"]);
        rig.anna.post(&path, json!({ "decision": "allow" })).await.is_invalid(&["grant"]);
        let without_mailbox = with_members(decision, json!({ "grant": { "name": "x" } }));
        rig.anna.post(&path, without_mailbox).await.is_invalid(&["mailboxIds"]);
        assert!(rig.anna.get(AGENTS).await.is_ok().items().is_empty());
    }

    async fn a_token_opens_the_tools_and_nothing_else(store) {
        let rig = MailRig::with_agents(store).await;
        let client = rig.registered_application().await;
        let tokens = rig.first_tokens(&client, json!({ "sending": "direct", "canDraft": true })).await;
        let connected = rig.with_token(&tokens.access);
        for path in [OWN_MAILBOXES, AGENTS, "/api/v1/me", "/api/v1/admin/users"] {
            assert!(connected.get(path).await.status.is_client_error(), "{path}");
        }

        rig.with_token(&tokens.refresh).is_no_agent().await;
        rig.suspend(&rig.acme).await;
        is_oauth_error(&rig.refreshed(&client, &tokens.refresh).await, "invalid_grant");
        connected.ask_mcp("tools/list", json!({})).await.is_problem(ErrorCode::TenantDisabled);
    }

    async fn a_registration_is_checked(store) {
        let rig = MailRig::with_agents(store).await;
        let many: Vec<_> = (0..11).map(|number| format!("https://app.example/{number}")).collect();
        for uris in [
            json!([]),
            json!(["http://app.example/callback"]),
            json!(["https://user@app.example/callback"]),
            json!(["https://app.example/callback#part"]),
            json!(["javascript:alert(1)"]),
            json!(["data:text/html,x"]),
            json!(["callback"]),
            json!([RETURNS_TO, "file:///etc/passwd"]),
            json!([format!("https://app.example/{}", "x".repeat(2000))]),
            json!(many),
        ] {
            let answer = rig.anonymous().post(REGISTER, json!({ "client_name": "x", "redirect_uris": uris })).await;
            is_oauth_error(&answer, "invalid_redirect_uri");
        }

        for body in ["[]", "{", "{\"redirect_uris\":7}"] {
            let answer = rig.anonymous().send_json(Method::POST, REGISTER, body).await;
            is_oauth_error(&answer, "invalid_client_metadata");
        }

        for uri in ["https://app.example/callback?x=1", "http://localhost/callback", "http://[::1]/", "app.x:/cb"] {
            let answer = rig.anonymous().post(REGISTER, json!({ "redirect_uris": [uri] })).await;
            assert_eq!(answer.status, StatusCode::CREATED, "{uri}: {}", answer.text());
        }
    }

    async fn one_address_registers_a_limited_number_of_applications(store) {
        let rig = MailRig::with_agents(store).await;
        let from = |address| rig.anonymous().at_address(address);
        let metadata = json!({ "redirect_uris": [RETURNS_TO] });
        for number in 0..100 {
            let address = if number % 2 == 0 { "2001:db8:1:2::1" } else { "2001:db8:1:2::ffff" };
            assert_eq!(from(address).post(REGISTER, metadata.clone()).await.status, StatusCode::CREATED);
        }

        let refused = from("2001:db8:1:2::2").post(REGISTER, metadata.clone()).await;
        assert_eq!(refused.is_problem(ErrorCode::RateLimited).header("Retry-After"), Some("3600"));
        assert_eq!(from("2001:db8:1:3::1").post(REGISTER, metadata.clone()).await.status, StatusCode::CREATED);
        rig.clock.advance(HOUR);
        assert_eq!(from("2001:db8:1:2::2").post(REGISTER, metadata).await.status, StatusCode::CREATED);
    }

    async fn the_server_describes_its_sign_in(store) {
        let rig = MailRig::with_agents(store).await;
        for path in ["/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp"] {
            let resource = rig.anonymous().get(path).await.is_ok();
            assert_eq!(resource["resource"], "https://mail.example.com/mcp");
            assert_eq!(resource["authorization_servers"], json!([SITE]));
        }

        let server = rig.anonymous().get("/.well-known/oauth-authorization-server").await.is_ok();
        assert_eq!(server["issuer"], SITE);
        for (name, path) in [
            ("authorization_endpoint", AUTHORIZE),
            ("token_endpoint", TOKEN),
            ("registration_endpoint", REGISTER),
            ("revocation_endpoint", REVOKE),
        ] {
            assert_eq!(server[name], format!("{SITE}{path}"));
        }

        assert_eq!(server["code_challenge_methods_supported"], json!(["S256"]));
        assert_eq!(server["token_endpoint_auth_methods_supported"], json!(["none"]));
        for name in ["client_id_metadata_document_supported", "authorization_response_iss_parameter_supported"] {
            assert_eq!(server[name], true, "{name}");
        }
    }

    async fn registration_can_be_turned_off(store) {
        let settings = with_settings(&[("Dashboard:PublicUrl", SITE), ("Mcp:AllowRegistration", "false")]);
        let rig = MailRig::with(store, settings).await;
        let metadata = json!({ "redirect_uris": [RETURNS_TO] });
        rig.anonymous().post(REGISTER, metadata).await.is_problem(ErrorCode::NotFound);
        let server = rig.anonymous().get("/.well-known/oauth-authorization-server").await.is_ok();
        assert_eq!(server["registration_endpoint"], Value::Null);
        let capabilities = rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        assert_eq!(capabilities["aiAccess"]["url"], "https://mail.example.com/mcp");
        assert_eq!(capabilities["aiAccess"]["allowsRegistration"], false);
    }

    async fn without_a_public_address_nobody_signs_in_this_way(store) {
        let rig = MailRig::with(store, ApiSetup::default()).await;
        let nobody = rig.anonymous();
        for path in ["/.well-known/oauth-protected-resource", "/.well-known/oauth-authorization-server", AUTHORIZE] {
            nobody.get(path).await.is_problem(ErrorCode::NotFound);
        }

        for path in [TOKEN, REVOKE] {
            rig.oauth_form(path, &[("token", "x")]).await.is_problem(ErrorCode::NotFound);
        }

        nobody.post(REGISTER, json!({ "redirect_uris": [RETURNS_TO] })).await.is_problem(ErrorCode::NotFound);
        rig.anna.get(&format!("{CONSENT}?{}", query_of(&question("x")))).await.is_problem(ErrorCode::NotFound);
    }
}
