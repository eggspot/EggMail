use std::collections::BTreeSet;

use bytes::Bytes;
use eggmail_server::api::audited::is_audited;
use eggmail_server::api::authentication::{AdminKeyScopes, AdminScope, Scope};
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::Tenant;
use http::{Method, StatusCode};
use serde_json::json;

use crate::api_rig::{Answer, ApiRig, Client, one_with, text_of, with_settings};
use crate::gateway_rig::GATEWAY_ON;
use crate::route_index::{API, Route, documented_routes};
use crate::stores::TestStore;

const AN_ID: &str = "0123456789abcdef0123456789abcdef";
const TOKEN: &str = "X-CSRF-Token";
const SUPPRESSIONS: &str = "/api/v1/suppressions";
const API_KEYS: &str = "/api/v1/api-keys";
const MAIL_EVENTS: &str = "/api/v1/mail/events";
const JSON: Option<&str> = Some("application/json");

#[derive(Debug, Clone, Copy, PartialEq)]
enum Access {
    Anyone,
    AnyCaller,
    SignedInUser,
    Administrator,
    PartOfAdministration(AdminScope),
    Tenant(Scope),
    TenantWithSomeScope,
    CompanyItself(Scope),
    TenantWithEveryScope,
    UserOfTenant,
    Person,
    PersonSignedIn,
    LinkedServer,
}

impl Access {
    fn of(route: &Route) -> Self {
        let path = route.path.strip_prefix(API).expect("a path of the API");
        let reads = route.method == "GET";
        let is_below = |prefix: &str| path.starts_with(prefix);
        match path {
            "/capabilities" => Self::Anyone,
            _ if path == "/session" || is_below("/session/") => Self::Anyone,
            "/mail/imports/microsoft/callback" | "/gateway/link-requests" => Self::Anyone,
            "/mail/mailboxes/{id}/imports/microsoft" => Self::PersonSignedIn,
            "/me" => Self::AnyCaller,
            _ if is_below("/me/") => Self::SignedInUser,
            "/policy" => Self::TenantWithSomeScope,
            "/domains" | "/mailboxes" if reads => Self::TenantWithSomeScope,
            "/settings" if !reads => Self::UserOfTenant,
            "/settings" => Self::Tenant(Scope::Read),
            "/messages" if !reads => Self::Tenant(Scope::Send),
            "/admin/tenants/{id}/sending-address" => Self::Administrator,
            _ if is_below("/admin/tenants") => Self::PartOfAdministration(AdminScope::Tenants),
            _ if is_below("/admin/users") => Self::PartOfAdministration(AdminScope::Users),
            _ if is_below("/admin/usage") => Self::PartOfAdministration(AdminScope::Usage),
            _ if is_below("/admin/") => Self::Administrator,
            "/mail/app-passwords" | "/mail/agents" | "/mail/linked-servers" if !reads => Self::PersonSignedIn,
            "/mail/agents/{agentId}" if route.method == "PATCH" => Self::PersonSignedIn,
            "/mail/agent-consent" | "/mail/link-requests/{code}" => Self::PersonSignedIn,
            _ if is_below("/gateway/") => Self::LinkedServer,
            _ if is_below("/mail/") => Self::Person,
            _ if is_below("/mailboxes") => Self::Tenant(Scope::Mailboxes),
            _ if is_below("/messages") && reads => Self::Tenant(Scope::Read),
            _ if is_below("/messages/") => Self::Tenant(Scope::Send),
            _ if is_below("/stats") => Self::Tenant(Scope::Read),
            "/usage/mailboxes" => Self::Tenant(Scope::Mailboxes),
            _ if is_below("/usage") => Self::Tenant(Scope::Read),
            _ if is_below("/inbound/") || is_below("/domains/") && path.contains("/inbound") => {
                Self::Tenant(if reads { Scope::InboundRead } else { Scope::InboundWrite })
            }
            _ if is_below("/domains") => Self::Tenant(Scope::Domains),
            _ if is_below("/webhook") => Self::Tenant(Scope::Webhooks),
            _ if is_below("/suppressions") => Self::Tenant(Scope::Suppressions),
            _ if is_below("/people") || is_below("/groups") => Self::Tenant(Scope::People),
            "/identity-provider" if !reads => Self::TenantWithEveryScope,
            "/identity-provider" => Self::Tenant(Scope::People),
            _ if is_below("/mail-rules") || is_below("/senders") => Self::Tenant(Scope::Protection),
            "/quarantine/{id}/raw" => Self::CompanyItself(Scope::Protection),
            _ if is_below("/compliance/") => Self::CompanyItself(Scope::Compliance),
            _ if is_below("/quarantine") => Self::Tenant(Scope::Protection),
            _ if is_below("/audit") || is_below("/holds") => Self::Tenant(Scope::Compliance),
            _ if is_below("/api-keys") || is_below("/smtp-credentials") => Self::Tenant(Scope::Keys),
            _ => panic!("decide who may call {route:?} and add it here and to docs/security-test-map.md"),
        }
    }

    fn is_of_administration(self) -> bool {
        matches!(self, Self::Administrator | Self::PartOfAdministration(_))
    }

    fn is_of_person(self) -> bool {
        matches!(self, Self::Person | Self::PersonSignedIn)
    }

    fn is_of_tenant(self) -> bool {
        self.is_open_to_keys() || self == Self::UserOfTenant
    }

    fn is_open_to_keys(self) -> bool {
        let is_shared = matches!(self, Self::Tenant(_) | Self::TenantWithSomeScope);
        is_shared || matches!(self, Self::CompanyItself(_) | Self::TenantWithEveryScope)
    }
}

fn routes_with(is_wanted: impl Fn(Access) -> bool) -> Vec<Route> {
    let routes = documented_routes().into_iter().filter(|route| route.path.starts_with(API));
    let routes: Vec<_> = routes.filter(|route| is_wanted(Access::of(route))).collect();
    assert!(!routes.is_empty());
    routes
}

fn protected_routes() -> Vec<Route> {
    routes_with(|access| access != Access::Anyone)
}

fn routes_of_people_and_keys() -> Vec<Route> {
    routes_with(|access| !matches!(access, Access::Anyone | Access::LinkedServer))
}

fn changing(routes: Vec<Route>) -> Vec<Route> {
    routes.into_iter().filter(|route| route.method != "GET").collect()
}

async fn all_refuse(client: &Client, routes: &[Route], code: ErrorCode) {
    for route in routes {
        let answer = route.call(client, AN_ID).await;
        assert_eq!(answer["code"], code.name(), "{route:?}: {}", answer.text());
        answer.is_problem(code);
    }
}

#[track_caller]
fn is_no_fault_of_the_server(route: &Route, answer: &Answer) {
    let told = format!("{route:?}: {} {}", answer.status, answer.text());
    let is_expected = !answer.status.is_server_error() || answer.status == StatusCode::SERVICE_UNAVAILABLE;
    assert!(is_expected, "{told}");
    if answer.status.is_client_error() || answer.status.is_server_error() {
        assert_eq!(answer.header("Content-Type"), Some("application/problem+json"), "{told}");
        assert_ne!(answer["code"], ErrorCode::ServerError.name(), "{told}");
    }
}

async fn with_every_route(store: TestStore) -> ApiRig {
    ApiRig::with(store, with_settings(&GATEWAY_ON)).await
}

async fn signed_in(store: TestStore, name: &str) -> (ApiRig, Client) {
    let rig = with_every_route(store).await;
    let client = if name == "root" { rig.admin_of(&rig.acme).await } else { rig.signed_in(name).await };
    (rig, client)
}

fn acting_for(client: &Client, tenant: &Tenant) -> Client {
    client.clone().acting_for(tenant.id)
}

#[test]
fn every_scope_opens_a_route_and_every_route_has_an_owner() {
    assert!(protected_routes().len() >= 90);
    for scope in Scope::ALL {
        assert!(!routes_with(|access| access == Access::Tenant(scope)).is_empty(), "{}", scope.name());
    }

    for scope in AdminScope::ALL {
        let opens = |access| access == Access::PartOfAdministration(scope);
        assert!(!routes_with(opens).is_empty(), "{}", scope.name());
    }
}

#[test]
fn every_change_of_a_company_or_the_server_is_audited() {
    let is_a_change_of_settings = |access: Access| access.is_of_tenant() || access.is_of_administration();
    let not_audited = changing(routes_with(is_a_change_of_settings)).into_iter().filter(|route| {
        let path = route.path.strip_prefix(API).expect("a path of the API");
        !is_audited(&route.method(), path)
    });
    let paths: BTreeSet<String> = not_audited.map(|route| route.path).collect();
    let is_mail_of_a_program = |path: &String| path.starts_with("/api/v1/messages");
    let others: Vec<_> = paths.iter().filter(|path| !is_mail_of_a_program(path)).collect();
    assert_eq!(others, ["/api/v1/domains/{id}/verify"]);
}

on_sqlite_store! {
    async fn every_route_refuses_a_caller_without_usable_credentials(store) {
        let rig = with_every_route(store).await;
        let unknown_key = format!("egm_AAAAAAAA_{}", "A".repeat(43));
        let unknown_session = format!("eggmail_session={}", "A".repeat(43));
        let unknown_token = format!("Bearer egmt_AAAAAAAA_{}", "A".repeat(43));
        let credentials: [(&str, &str); 13] = [
            ("Authorization", &unknown_token),
            ("X-Nothing", "none"),
            ("Authorization", "Bearer not-a-key"),
            ("Authorization", &format!("Bearer {unknown_key}")),
            ("Authorization", &format!("bearer {unknown_key}")),
            ("Authorization", "Bearer "),
            ("Authorization", "Basic YWRtaW46YWRtaW4="),
            ("Authorization", "Negotiate abc"),
            ("Cookie", "eggmail_session=garbage"),
            ("Cookie", &unknown_session),
            ("Cookie", "eggmail_session=;"),
            ("Cookie", "eggmail_session=%00"),
            ("Cookie", "other=1; eggmail_session=x"),
        ];
        for (header, value) in credentials {
            let client = rig.anonymous().with(TOKEN, "garbage").with(header, value);
            all_refuse(&client, &protected_routes(), ErrorCode::Unauthorized).await;
        }
    }

    async fn a_revoked_key_opens_no_route(store) {
        let rig = with_every_route(store).await;
        let key = rig.acme_key().await;
        let alice = rig.signed_in("alice").await;
        let keys = alice.get(API_KEYS).await.is_ok();
        let id = text_of(&one_with(&keys.json, "name", "test key")["id"]).to_owned();
        alice.delete(&format!("{API_KEYS}/{id}")).await.has_no_content();
        all_refuse(&key, &protected_routes(), ErrorCode::Unauthorized).await;
    }

    async fn a_suspended_tenant_reaches_none_of_its_routes(store) {
        let rig = with_every_route(store).await;
        let callers = [rig.key_of(&rig.globex).await, rig.signed_in("bob").await];
        rig.suspend(&rig.globex).await;
        let of_users = |access: Access| access.is_of_tenant() || access.is_of_person();
        all_refuse(&callers[0], &routes_with(Access::is_open_to_keys), ErrorCode::TenantDisabled).await;
        all_refuse(&callers[1], &routes_with(of_users), ErrorCode::TenantDisabled).await;
    }

    async fn every_change_in_a_session_needs_exactly_its_token(store) {
        let (rig, alice) = signed_in(store, "alice").await;
        let root = rig.admin_of(&rig.acme).await;
        for client in [alice, root] {
            let token = client.csrf_token().to_owned();
            let start_of_token = &token[..token.len() - 1];
            let changes = changing(routes_of_people_and_keys());
            all_refuse(&client.clone().without_csrf_token(), &changes, ErrorCode::Forbidden).await;
            for wrong in ["not-the-token", start_of_token, ""] {
                let client = client.clone().with(TOKEN, wrong);
                all_refuse(&client, &changes, ErrorCode::Forbidden).await;
            }
        }
    }

    async fn the_token_belongs_to_one_session_and_is_read_from_its_header_only(store) {
        let (rig, alice) = signed_in(store, "alice").await;
        let token = alice.csrf_token().to_owned();
        let body = json!({ "address": "x@example.org" });
        let other_session = rig.signed_in("alice").await.with(TOKEN, &token);
        other_session.post(SUPPRESSIONS, body.clone()).await.is_problem(ErrorCode::Forbidden);

        let without = alice.clone().without_csrf_token();
        let in_query = format!("{SUPPRESSIONS}?csrf={token}&{TOKEN}={token}");
        without.post(&in_query, body.clone()).await.is_problem(ErrorCode::Forbidden);
        let in_body = json!({ "address": "x@example.org", "csrfToken": token, TOKEN: token });
        without.post(SUPPRESSIONS, in_body).await.is_problem(ErrorCode::Forbidden);
        let in_cookie = format!("{}; {TOKEN}={token}", alice.cookie());
        without.with("Cookie", &in_cookie).post(SUPPRESSIONS, body.clone()).await.is_problem(ErrorCode::Forbidden);
        alice.post(SUPPRESSIONS, body).await.is_created();
    }

    async fn reading_needs_no_token_and_changes_nothing(store) {
        let (_rig, alice) = signed_in(store, "alice").await;
        let alice = alice.without_csrf_token();
        let before = alice.get(SUPPRESSIONS).await.is_ok();
        for route in routes_with(Access::is_of_tenant).iter().filter(|route| route.method == "GET") {
            is_no_fault_of_the_server(route, &route.call(&alice, AN_ID).await);
        }

        assert_eq!(alice.get(SUPPRESSIONS).await.is_ok().body, before.body);
    }

    async fn neither_a_tenant_user_nor_a_key_reaches_the_administration(store) {
        let (rig, alice) = signed_in(store, "alice").await;
        let key = rig.acme_key().await;
        let routes = routes_with(Access::is_of_administration);
        let callers =
            [acting_for(&key, &rig.acme), acting_for(&alice, &rig.acme), acting_for(&alice, &rig.globex), key, alice];
        for client in callers {
            all_refuse(&client, &routes, ErrorCode::Forbidden).await;
        }
    }

    async fn nobody_in_a_tenant_can_act_for_another_one(store) {
        let (rig, alice) = signed_in(store, "alice").await;
        let key = rig.acme_key().await;
        for client in [alice, key] {
            let client = acting_for(&client, &rig.globex);
            all_refuse(&client, &routes_with(Access::is_of_tenant), ErrorCode::Forbidden).await;
        }
    }

    async fn a_key_is_no_signed_in_user(store) {
        let rig = with_every_route(store).await;
        let key = rig.acme_key().await;
        let of_people = |access: Access| {
            access.is_of_person() || matches!(access, Access::SignedInUser | Access::UserOfTenant)
        };
        all_refuse(&key, &routes_with(of_people), ErrorCode::Forbidden).await;
    }

    async fn only_a_linked_server_fetches_the_mail_held_for_it(store) {
        let (rig, alice) = signed_in(store, "alice").await;
        let callers = [
            rig.signed_in("root").await,
            rig.acme_key().await,
            rig.admin_key_with(&AdminKeyScopes::all_names()).await,
            rig.token_of("alice").await,
            alice,
        ];
        for client in callers {
            all_refuse(&client, &routes_with(|access| access == Access::LinkedServer), ErrorCode::Unauthorized).await;
        }
    }

    async fn an_administrator_reads_nobodys_mail(store) {
        let (rig, root) = signed_in(store, "root").await;
        let of_company = routes_with(|access| matches!(access, Access::CompanyItself(_)));
        all_refuse(&root, &of_company, ErrorCode::Forbidden).await;
        let routes = routes_with(Access::is_of_person);
        for client in [root, rig.signed_in("root").await] {
            all_refuse(&client, &routes, ErrorCode::Forbidden).await;
        }
    }

    async fn an_access_token_opens_mail_and_nothing_else(store) {
        let rig = with_every_route(store).await;
        let token = rig.token_of("alice").await;
        let is_other = |access| !matches!(access, Access::Anyone | Access::Person | Access::LinkedServer);
        all_refuse(&token, &routes_with(is_other), ErrorCode::Forbidden).await;
        all_refuse(&acting_for(&token, &rig.acme), &routes_with(is_other), ErrorCode::Forbidden).await;
        for route in routes_with(|access| access == Access::Person).iter().filter(|route| route.path != MAIL_EVENTS) {
            let answer = route.call(&token, AN_ID).await;
            let is_expected = match answer.status {
                StatusCode::NOT_FOUND => route.path.contains('{'),
                StatusCode::BAD_REQUEST => !route.path.starts_with("/api/v1/mail/mailboxes"),
                status => status.is_success() && !route.path.contains('{'),
            };
            assert!(is_expected, "{route:?}: {} {}", answer.status, answer.text());
        }
    }

    async fn a_scope_opens_its_own_routes_and_no_others(store) {
        let rig = with_every_route(store).await;
        for scope in Scope::ALL {
            let others: Vec<_> = Scope::ALL.into_iter().filter(|other| *other != scope).collect();
            let without = rig.key_with(&rig.acme, &others).await;
            let routes = routes_with(|access| [Access::Tenant(scope), Access::CompanyItself(scope)].contains(&access));
            all_refuse(&without, &routes, ErrorCode::Forbidden).await;

            let only = rig.key_with(&rig.acme, &[scope]).await;
            let for_all = routes_with(|access| access == Access::TenantWithEveryScope);
            all_refuse(&only, &for_all, ErrorCode::Forbidden).await;
            all_refuse(&without, &for_all, ErrorCode::Forbidden).await;
            let with_send = rig.key_with(&rig.acme, &[scope, Scope::Send]).await;
            for route in routes {
                let grants_sending = route.method == "POST" && route.path.ends_with("/smtp-credentials");
                let answer = route.call(if grants_sending { &with_send } else { &only }, AN_ID).await;
                let is_refused = matches!(answer.status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
                assert!(!is_refused, "{route:?}: {}", answer.text());
            }
        }
    }

    async fn an_admin_key_opens_the_routes_of_its_scopes_and_no_others(store) {
        let rig = with_every_route(store).await;
        let names = AdminKeyScopes::all_names();
        let every_scope = rig.admin_key_with(&names).await.acting_for(rig.acme.id);
        let of_people = |access: Access| {
            let is_other = matches!(
                access,
                Access::Administrator | Access::SignedInUser | Access::UserOfTenant | Access::CompanyItself(_)
            );
            is_other || access.is_of_person()
        };
        all_refuse(&every_scope, &routes_with(of_people), ErrorCode::Forbidden).await;
        for name in &names {
            let is_opened = |access| match access {
                Access::PartOfAdministration(scope) => scope.name() == *name,
                Access::Tenant(scope) => scope.name() == *name,
                _ => false,
            };
            let routes = routes_with(is_opened);
            let others: Vec<_> = names.iter().copied().filter(|other| other != name).collect();
            let without = rig.admin_key_with(&others).await.acting_for(rig.acme.id);
            all_refuse(&without, &routes, ErrorCode::Forbidden).await;

            let only = rig.admin_key_with(&[*name]).await.acting_for(rig.acme.id);
            let with_send = rig.admin_key_with(&[*name, "send"]).await.acting_for(rig.acme.id);
            for route in routes {
                let grants_sending = route.method == "POST" && route.path.ends_with("/smtp-credentials");
                let answer = route.call(if grants_sending { &with_send } else { &only }, AN_ID).await;
                let is_refused = matches!(answer.status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
                assert!(!is_refused, "{route:?}: {}", answer.text());
            }
        }
    }

    async fn no_hostile_body_is_an_error_of_the_server(store) {
        let (rig, alice) = signed_in(store, "alice").await;
        let callers = [rig.admin_of(&rig.acme).await, rig.acme_key().await, alice];
        let bodies = [
            ("", JSON),
            ("{}", JSON),
            ("[]", JSON),
            ("null", JSON),
            ("\"text\"", JSON),
            ("123456789012345678901234567890", JSON),
            ("{", JSON),
            ("{\"a\":1,\"a\":2}", JSON),
            ("\u{feff}{}", JSON),
            ("{\"name\":\"\\ud800\"}", JSON),
            ("{}", None),
            ("{}", Some("text/plain")),
            ("{}", Some("application/json; charset=utf-7")),
            ("{}", Some("multipart/form-data; boundary=x")),
            ("a=b&c=d", Some("application/x-www-form-urlencoded")),
        ];
        for client in callers {
            for route in changing(protected_routes()) {
                for (body, content_type) in bodies {
                    let body = Bytes::from_static(body.as_bytes());
                    let answer = client.send(route.method(), &route.with_ids(AN_ID), content_type, body).await;
                    is_no_fault_of_the_server(&route, &answer);
                }
            }
        }
    }

    async fn a_deep_or_huge_body_is_refused_with_a_short_answer(store) {
        let (_rig, root) = signed_in(store, "root").await;
        let members: Vec<_> = (0..20_000).map(|index| format!("\"k{index}\":{index}")).collect();
        let bodies = [
            format!("{}{}", "[".repeat(20_000), "]".repeat(20_000)),
            format!("{}1{}", "{\"a\":".repeat(20_000), "}".repeat(20_000)),
            format!("{{\"values\":{}1{}}}", "[".repeat(20_000), "]".repeat(20_000)),
            format!("{{{}}}", members.join(",")),
            format!("{{\"name\":\"{}\"}}", "x".repeat(2_000_000)),
        ];
        let bodies = bodies.map(Bytes::from);
        for route in changing(protected_routes()) {
            for body in &bodies {
                let answer = root.send(route.method(), &route.with_ids(AN_ID), JSON, body.clone()).await;
                is_no_fault_of_the_server(&route, &answer);
                assert!(answer.body.len() < 10_000, "{route:?} answered with {} bytes", answer.body.len());
            }
        }
    }

    async fn an_id_that_cannot_exist_is_not_found_or_invalid(store) {
        let (rig, root) = signed_in(store, "root").await;
        let alice = rig.signed_in("alice").await;
        let ids = [
            "not-an-id",
            "00000000000000000000000000000000",
            "ffffffffffffffffffffffffffffffff",
            "0123456789abcdef0123456789abcdeg",
            "01234567-89ab-cdef-0123-456789abcdef",
            "..%2f..%2fetc%2fpasswd",
            "%27%20OR%201%3D1--",
            "%E2%80%AE%E2%80%AE",
            "%ff%fe",
            "%00",
        ];
        for route in routes_of_people_and_keys().iter().filter(|route| route.path.contains('{')) {
            let access = Access::of(route);
            let is_closed_to_root = access.is_of_person() || matches!(access, Access::CompanyItself(_));
            let client = if is_closed_to_root { &alice } else { &root };
            for id in ids {
                let answer = route.call(client, id).await;
                is_no_fault_of_the_server(route, &answer);
                let is_refused = matches!(answer.status, StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST);
                assert!(is_refused, "{route:?} {id}: {} {}", answer.status, answer.text());
            }
        }
    }

    async fn no_answer_can_be_cached_sniffed_or_read_by_another_site(store) {
        let (rig, alice) = signed_in(store, "alice").await;
        for route in routes_with(|_| true).into_iter().filter(|route| route.path != MAIL_EVENTS) {
            for client in [&alice, &rig.anonymous()] {
                let answer = route.call(client, AN_ID).await;
                assert_eq!(answer.header("Cache-Control"), Some("no-store"), "{route:?}");
                assert_eq!(answer.header("X-Content-Type-Options"), Some("nosniff"), "{route:?}");
                assert!(answer.header("X-Request-Id").is_some_and(|id| id.starts_with("req_")), "{route:?}");
                for name in ["Server", "X-Powered-By", "Access-Control-Allow-Origin"] {
                    assert_eq!(answer.header(name), None, "{route:?}");
                }

                for internal in ["panicked", ".rs:", env!("CARGO_MANIFEST_DIR")] {
                    assert!(!answer.text().contains(internal), "{route:?}: {}", answer.text());
                }
            }

            let asks_first = alice
                .clone()
                .with("Origin", "https://evil.example")
                .with("Access-Control-Request-Method", &route.method)
                .with("Access-Control-Request-Headers", "authorization,x-csrf-token");
            let permission = asks_first.send(Method::OPTIONS, &route.with_ids(AN_ID), None, Bytes::new()).await;
            for name in ["Origin", "Credentials", "Headers", "Methods"] {
                assert_eq!(permission.header(&format!("Access-Control-Allow-{name}")), None, "{route:?}");
            }
        }
    }

    async fn a_method_without_a_route_never_runs_as_another_one(store) {
        let (_rig, alice) = signed_in(store, "alice").await;
        for method in ["PROPFIND", "PURGE", "PUT", "PATCH", "DELETE"] {
            let body = json!({ "name": "by another method", "scopes": ["read"] }).to_string();
            let method: Method = method.parse().expect("a method");
            alice.send_json(method, API_KEYS, &body).await.is_problem(ErrorCode::NotFound);
        }

        let asks_to_delete = alice
            .clone()
            .with("X-HTTP-Method-Override", "DELETE")
            .with("X-Method-Override", "DELETE");
        asks_to_delete.get(API_KEYS).await.is_ok();
        assert_eq!(alice.get(API_KEYS).await.is_ok().json, json!([]));
    }
}
