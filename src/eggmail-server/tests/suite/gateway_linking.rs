use std::ops::Deref;

use eggmail_core::hex;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::security::api_keys::{self, KeyKind};
use eggmail_storage::records::{DashboardRole, DomainStatus};
use http::StatusCode;
use serde_json::{Value, json};

use crate::api_mail::has_reason;
use crate::api_rig::{Answer, ApiRig, Client, texts_of, with_settings};
use crate::gateway_rig::{GATEWAY_HOST, GATEWAY_ON, GATEWAY_SITE};
use crate::stores::{DAY, HOUR, MINUTE, SECOND, TestStore};

const REQUESTS: &str = "/api/v1/gateway/link-requests";
const LINK: &str = "/api/v1/gateway/link";
const ADDRESSES: &str = "/api/v1/gateway/link/addresses";
const MAIL: &str = "/api/v1/gateway/mail";
const SERVERS: &str = "/api/v1/mail/linked-servers";
const EVERY_SERVER: &str = "/api/v1/admin/linked-servers";
const SHARED: &str = "example.com";
const LAPTOP: &str = "laptop@example.com";
const HOME: &str = "home@globex.test";

struct GatewayRig {
    rig: ApiRig,
    bob: Client,
}

struct Asking {
    server: Client,
    code: String,
}

struct Server {
    client: Client,
    id: String,
}

impl Deref for GatewayRig {
    type Target = ApiRig;

    fn deref(&self) -> &ApiRig {
        &self.rig
    }
}

impl GatewayRig {
    async fn new(store: TestStore) -> Self {
        Self::with(store, &[]).await
    }

    async fn with(store: TestStore, settings: &[(&'static str, &'static str)]) -> Self {
        let settings = [&GATEWAY_ON[..], &[("Gateway:SharedDomain", SHARED)], settings].concat();
        let rig = ApiRig::with(store, with_settings(&settings)).await;
        let bob = rig.signed_in("bob").await;
        Self { rig, bob }
    }

    async fn ask(&self) -> Asking {
        let secret = api_keys::generate(KeyKind::LinkedServer);
        let request = json!({ "name": "Laptop", "secretDigest": hex::encode(&secret.digest) });
        let asked = self.anonymous().post(REQUESTS, request).await.is_created();
        Asking { server: self.anonymous().with_key(&secret.token), code: asked.string("code").to_owned() }
    }

    async fn link(&self, person: &Client, address: &str) -> Server {
        let Asking { server, code } = self.ask().await;
        let approved = approve(person, &code, address).await.is_created();
        Server { client: server, id: approved.id() }
    }

    async fn addresses(&self) -> Vec<String> {
        let addresses = self.config.gateway_addresses(None).await.expect("the addresses are readable");
        addresses.into_iter().map(|address| address.address).collect()
    }
}

async fn approve(person: &Client, code: &str, address: &str) -> Answer {
    person.post(SERVERS, json!({ "code": code, "address": address })).await
}

fn request_path(code: &str) -> String {
    format!("/api/v1/mail/link-requests/{code}")
}

fn server_path(id: &str) -> String {
    format!("{SERVERS}/{id}")
}

async fn is_not_linked(server: &Client) {
    server.get(LINK).await.is_problem(ErrorCode::Unauthorized);
    server.get(MAIL).await.is_problem(ErrorCode::Unauthorized);
}

on_both_stores! {
    async fn a_server_is_linked_once_a_person_approves_its_code(store) {
        let rig = GatewayRig::new(store).await;
        let secret = api_keys::generate(KeyKind::LinkedServer);
        let request = json!({ "name": " Laptop ", "secretDigest": hex::encode(&secret.digest) });
        let asked = rig.anonymous().at_address("203.0.113.50").post(REQUESTS, request).await.is_created();
        let code = asked.string("code").to_owned();
        assert_eq!(asked["approvalUrl"], format!("{GATEWAY_SITE}/mail/connect-server?code={code}"));
        assert_eq!(asked["expiresAt"], "2026-10-12T12:40:00.000Z");
        let server = rig.anonymous().with_key(&secret.token);
        assert_eq!(server.get(LINK).await.is_accepted()["status"], "waiting");

        let shown = rig.bob.get(&request_path(&code.to_lowercase())).await.is_ok();
        let expected = json!({
            "code": code,
            "name": "Laptop",
            "askedFrom": "203.0.113.50",
            "createdAt": "2026-10-12T12:30:00.000Z",
            "expiresAt": "2026-10-12T12:40:00.000Z",
            "sharedDomain": SHARED,
            "ownDomains": ["globex.test"],
        });
        assert_eq!(shown.json, expected);

        let approved = approve(&rig.bob, &code, "Laptop@Example.com").await.is_created();
        let id = approved.id();
        assert_eq!(approved.header("Location"), Some(server_path(&id).as_str()));
        let expected = json!({
            "id": id,
            "name": "Laptop",
            "domain": SHARED,
            "isShared": true,
            "addresses": [LAPTOP],
            "waitingMessages": 0,
            "waitingBytes": 0,
            "sentToday": 0,
            "createdAt": "2026-10-12T12:30:00.000Z",
            "lastConnectedAt": "2026-10-12T12:30:00.000Z",
        });
        assert_eq!(approved.json, expected);
        assert_eq!(rig.bob.get(SERVERS).await.is_ok().items(), std::slice::from_ref(&expected));
        let details = json!({
            "id": id,
            "name": "Laptop",
            "domain": SHARED,
            "isShared": true,
            "addresses": [LAPTOP],
            "submissionHost": GATEWAY_HOST,
            "submissionPort": 465,
        });
        assert_eq!(server.get(LINK).await.is_ok().json, details);
        server.get(MAIL).await.has_no_content();
        rig.bob.get(&request_path(&code)).await.is_problem(ErrorCode::NotFound);
        assert!(rig.logged().iter().any(|line| line.contains("Linked server added: actor user bob")));
    }

    async fn a_code_works_for_ten_minutes_and_once(store) {
        let rig = GatewayRig::new(store).await;
        let (late, used) = (rig.ask().await, rig.ask().await);
        approve(&rig.bob, &used.code, LAPTOP).await.is_created();
        has_reason(approve(&rig.bob, &used.code, "other@example.com").await, ErrorCode::Conflict, "request_expired");
        rig.pass(10 * MINUTE);
        rig.bob.get(&request_path(&late.code)).await.is_problem(ErrorCode::NotFound);
        has_reason(approve(&rig.bob, &late.code, "late@example.com").await, ErrorCode::Conflict, "request_expired");
        is_not_linked(&late.server).await;
        assert_eq!(rig.addresses().await, [LAPTOP]);
    }

    async fn a_person_can_turn_a_request_down(store) {
        let rig = GatewayRig::new(store).await;
        let asking = rig.ask().await;
        rig.bob.delete(&request_path(&asking.code)).await.has_no_content();
        is_not_linked(&asking.server).await;
        rig.bob.delete(&request_path(&asking.code)).await.is_problem(ErrorCode::NotFound);
    }

    async fn an_address_goes_to_one_server_only(store) {
        let rig = GatewayRig::new(store).await;
        rig.open_mailbox(&rig.acme, "anna@example.com", &["hello@example.com"]).await;
        rig.link(&rig.bob, LAPTOP).await;
        let code = rig.ask().await.code;
        let taken = [LAPTOP, "ANNA@example.com", "hello@example.com", "postmaster@example.com", "Admin@example.com"];
        for address in taken {
            has_reason(approve(&rig.bob, &code, address).await, ErrorCode::Conflict, "address_taken");
        }

        for address in ["me@globex.example", "me@nowhere.example"] {
            approve(&rig.bob, &code, address).await.is_invalid(&["address"]);
        }

        approve(&rig.bob, "AAAA-AAAA", "").await.is_invalid(&["code", "address"]);
        approve(&rig.bob, &code, "desktop@example.com").await.is_created();
        let alice = rig.signed_in("alice").await;
        let mailbox = json!({ "address": LAPTOP });
        alice.post("/api/v1/mailboxes", mailbox).await.is_problem(ErrorCode::Conflict);
    }

    async fn an_address_that_was_given_up_waits_for_its_owner(store) {
        let rig = GatewayRig::new(store).await;
        let server = rig.link(&rig.bob, LAPTOP).await;
        rig.bob.delete(&server_path(&server.id)).await.has_no_content();
        let alice = rig.signed_in("alice").await;
        let code = rig.ask().await.code;
        has_reason(approve(&alice, &code, LAPTOP).await, ErrorCode::Conflict, "address_taken");
        approve(&rig.bob, &code, LAPTOP).await.is_created();
    }

    async fn a_person_links_a_limited_number_of_servers(store) {
        let rig = GatewayRig::with(store, &[("Gateway:MaxServersPerPerson", "1")]).await;
        rig.link(&rig.bob, LAPTOP).await;
        let code = rig.ask().await.code;
        has_reason(approve(&rig.bob, &code, HOME).await, ErrorCode::Conflict, "too_many_servers");
        approve(&rig.signed_in("alice").await, &code, "desktop@example.com").await.is_created();
    }

    async fn a_server_with_a_domain_of_its_own_names_its_addresses(store) {
        let rig = GatewayRig::new(store).await;
        let home = rig.link(&rig.bob, HOME).await.client;
        assert_eq!(home.get(LINK).await.is_ok()["isShared"], false);
        rig.open_mailbox(&rig.globex, "carol@globex.test", &[]).await;
        let wanted = json!({ "addresses": ["Dan@Globex.test", "carol@globex.test", "eve@globex.test"] });
        let held = home.put(ADDRESSES, wanted).await.is_ok();
        assert_eq!(held["taken"], json!(["carol@globex.test"]));
        let mut addresses = rig.addresses().await;
        addresses.sort();
        assert_eq!(addresses, ["dan@globex.test", "eve@globex.test"]);
        let foreign = json!({ "addresses": ["dan@globex.test", LAPTOP, "nobody"] });
        home.put(ADDRESSES, foreign).await.is_invalid(&["addresses[1]", "addresses[2]"]);
        home.put(ADDRESSES, json!({ "addresses": vec![HOME; 1001] })).await.is_invalid(&["addresses"]);

        let laptop = rig.link(&rig.bob, LAPTOP).await.client;
        let more = json!({ "addresses": [LAPTOP, "more@example.com"] });
        has_reason(laptop.put(ADDRESSES, more).await, ErrorCode::Conflict, "shared_domain");
    }

    async fn only_an_administrator_of_a_tenant_links_its_domain(store) {
        let rig = GatewayRig::new(store).await;
        rig.add_user("carol", DashboardRole::Member, Some(&rig.globex)).await;
        rig.add_domain(&rig.globex, "pending.test", DomainStatus::Pending).await;
        let carol = rig.signed_in("carol").await;
        let code = rig.ask().await.code;
        assert_eq!(carol.get(&request_path(&code)).await.is_ok()["ownDomains"], json!([]));
        approve(&carol, &code, HOME).await.is_invalid(&["address"]);
        approve(&rig.bob, &code, "home@pending.test").await.is_invalid(&["address"]);
        approve(&rig.signed_in("alice").await, &code, HOME).await.is_invalid(&["address"]);
        approve(&carol, &code, LAPTOP).await.is_created();
        let token = rig.token_of("bob").await;
        has_reason(approve(&token, &code, HOME).await, ErrorCode::Forbidden, "sign_in_required");
    }

    async fn a_link_can_be_ended_from_every_side(store) {
        let rig = GatewayRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let root = rig.signed_in("root").await;
        let [first, second, third] = [
            rig.link(&rig.bob, "one@example.com").await,
            rig.link(&rig.bob, "two@example.com").await,
            rig.link(&rig.bob, "three@example.com").await,
        ];
        alice.delete(&server_path(&first.id)).await.is_problem(ErrorCode::NotFound);
        assert!(alice.get(SERVERS).await.is_ok().items().is_empty());
        assert_eq!(root.get(EVERY_SERVER).await.is_ok().items().len(), 3);

        first.client.delete(LINK).await.has_no_content();
        rig.bob.delete(&server_path(&second.id)).await.has_no_content();
        root.delete(&format!("{EVERY_SERVER}/{}", third.id)).await.has_no_content();
        for server in [&first, &second, &third] {
            is_not_linked(&server.client).await;
            rig.bob.delete(&server_path(&server.id)).await.is_problem(ErrorCode::NotFound);
        }

        assert!(rig.addresses().await.is_empty());
        let removed = rig.logged().into_iter().filter(|line| line.contains("Linked server removed")).count();
        assert_eq!(removed, 3);
    }

    async fn a_server_shows_when_it_was_there_last(store) {
        let rig = GatewayRig::new(store).await;
        let server = rig.link(&rig.bob, LAPTOP).await;
        rig.pass(HOUR);
        server.client.get(MAIL).await.has_no_content();
        let bob = rig.signed_in("bob").await;
        let last = |servers: Answer| texts_of(servers.is_ok().items(), "lastConnectedAt")[0].to_owned();
        assert_eq!(last(bob.get(SERVERS).await), "2026-10-12T13:30:00.000Z");
        rig.pass(MINUTE - SECOND);
        server.client.get(MAIL).await.has_no_content();
        assert_eq!(last(bob.get(SERVERS).await), "2026-10-12T13:30:00.000Z");
    }

    async fn a_server_lasts_as_long_as_the_account_that_linked_it(store) {
        let rig = GatewayRig::new(store).await;
        let server = rig.link(&rig.bob, LAPTOP).await.client;
        rig.pass(300 * DAY);
        server.get(LINK).await.is_ok();
        rig.suspend(&rig.globex).await;
        is_not_linked(&server).await;
    }
}

on_sqlite_store! {
    async fn a_request_needs_a_name_and_a_new_secret(store) {
        let rig = GatewayRig::new(store).await;
        let digest = "ab".repeat(32);
        let cases: [(Value, &[&str]); 4] = [
            (json!({ "name": "", "secretDigest": digest }), &["name"]),
            (json!({ "name": "n".repeat(101), "secretDigest": digest }), &["name"]),
            (json!({ "name": "Laptop\n", "secretDigest": "ab" }), &["secretDigest"]),
            (json!({ "name": "Lap\ntop", "secretDigest": "zz".repeat(32) }), &["name", "secretDigest"]),
        ];
        for (request, fields) in cases {
            rig.anonymous().post(REQUESTS, request).await.is_invalid(fields);
        }

        let request = json!({ "name": "Laptop", "secretDigest": digest });
        rig.anonymous().post(REQUESTS, request.clone()).await.is_created();
        let again = rig.anonymous().post(REQUESTS, request).await;
        has_reason(again, ErrorCode::Conflict, "secret_in_use");
    }

    async fn requests_from_one_address_are_limited(store) {
        let rig = GatewayRig::new(store).await;
        let request = json!({});
        for _ in 0..30 {
            rig.anonymous().post(REQUESTS, request.clone()).await.has_status(StatusCode::BAD_REQUEST);
        }

        let refused = rig.anonymous().post(REQUESTS, request.clone()).await.is_problem(ErrorCode::RateLimited);
        assert!(refused.header("Retry-After").is_some());
        let other = rig.anonymous().at_address("203.0.113.51").post(REQUESTS, request.clone()).await;
        other.has_status(StatusCode::BAD_REQUEST);
        rig.pass(HOUR);
        rig.anonymous().post(REQUESTS, request).await.has_status(StatusCode::BAD_REQUEST);
    }

    async fn a_server_that_is_no_gateway_says_so(store) {
        let rig = ApiRig::new(store).await;
        let bob = rig.signed_in("bob").await;
        let server = rig.anonymous().with_key(&api_keys::generate(KeyKind::LinkedServer).token);
        assert_eq!(rig.anonymous().get("/api/v1/capabilities").await.is_ok()["linkedServers"], Value::Null);
        let answers = [
            rig.anonymous().post(REQUESTS, json!({})).await,
            server.get(LINK).await,
            server.get(MAIL).await,
            bob.get(&request_path("BCDF-GHJK")).await,
            approve(&bob, "BCDF-GHJK", HOME).await,
        ];
        for answer in answers {
            answer.is_problem(ErrorCode::NotFound);
        }

        assert!(bob.get(SERVERS).await.is_ok().items().is_empty());
    }

    async fn the_webmail_learns_whether_servers_can_be_linked(store) {
        let rig = GatewayRig::new(store).await;
        let capabilities = rig.anonymous().get("/api/v1/capabilities").await.is_ok();
        assert_eq!(capabilities["linkedServers"], json!({ "sharedDomain": SHARED }));
    }

    async fn the_secret_of_a_server_opens_nothing_else(store) {
        let rig = GatewayRig::new(store).await;
        let server = rig.link(&rig.bob, LAPTOP).await.client;
        for path in ["/api/v1/me", "/api/v1/domains", SERVERS, EVERY_SERVER] {
            server.get(path).await.is_problem(ErrorCode::Forbidden);
        }

        for other in [rig.key_of(&rig.globex).await, rig.token_of("bob").await, rig.bob.clone()] {
            other.get(LINK).await.is_problem(ErrorCode::Unauthorized);
        }
    }

    async fn a_server_asks_for_mail_with_a_sensible_wait(store) {
        let rig = GatewayRig::new(store).await;
        let server = rig.link(&rig.bob, LAPTOP).await.client;
        for wait in ["-1", "51", "soon"] {
            server.get(&format!("{MAIL}?wait={wait}")).await.is_invalid(&["wait"]);
        }

        let nobody = format!("{MAIL}/0123456789abcdef0123456789abcdef/outcome");
        server.post(&nobody, json!({ "outcome": "stored" })).await.is_problem(ErrorCode::NotFound);
        rig.server.api.mail_gate.close();
        server.get(MAIL).await.is_problem(ErrorCode::NotReady);
    }
}
