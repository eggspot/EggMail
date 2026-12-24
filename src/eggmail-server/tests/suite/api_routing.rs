use eggmail_core::ids;
use eggmail_core::log::LogLevel;
use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{RelayRoute, TlsPolicy, TlsPolicyLevel};
use eggmail_testkit::PlainSecrets;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, items_of, text_of, with_settings};
use crate::stores::only;

const ROUTES: &str = "/api/v1/admin/relay-routes";
const POLICIES: &str = "/api/v1/admin/tls-policies";
const RELAY: &str = "smtp.relay.example";
const RELAY_PASSWORD: &str = "S3cret-relay-passw0rd!";
const MAX_ROUTES: usize = 50;
const MAX_DOMAINS: usize = 100;
const MAX_POLICIES: usize = 500;

fn route_with(members: Value) -> Value {
    let mut route = json!({ "name": "backup", "host": RELAY, "domains": ["partner.example"] });
    let Value::Object(members) = members else {
        panic!("{members} is not an object");
    };
    route.as_object_mut().expect("a route is an object").extend(members);
    route
}

fn route_with_login(members: Value) -> Value {
    let mut route = route_with(members);
    route["userName"] = json!("relay-user");
    route["password"] = json!(RELAY_PASSWORD);
    route
}

fn stored_route(name: &str, tls_mode: &str) -> RelayRoute {
    RelayRoute {
        id: ids::new_id(),
        name: name.to_owned(),
        host: "h.example".to_owned(),
        port: 587,
        tls_mode: tls_mode.to_owned(),
        user_name: None,
        password_protected: None,
        priority: 100,
        enabled: true,
        domains: vec!["a.example".to_owned()],
        sending_domains: Vec::new(),
    }
}

fn password_of(route: &RelayRoute) -> String {
    let protected = route.password_protected.as_ref().expect("a stored password");
    let password = PlainSecrets.unprotect(protected, SecretPurpose::RelayPassword).expect("a readable password");
    String::from_utf8(password.to_vec()).expect("a password is text")
}

fn path_of(collection: &str, answer: &Answer) -> String {
    format!("{collection}/{}", answer.id())
}

impl Answer {
    fn warnings(&self) -> Vec<&str> {
        items_of(&self["warnings"]).iter().map(text_of).collect()
    }

    #[track_caller]
    fn warns_of(&self, texts: &[&str]) {
        let is_about_all = |warning: &&str| texts.iter().all(|text| warning.contains(text));
        assert!(self.warnings().iter().any(is_about_all), "{texts:?} not in {:?}", self.warnings());
    }

    #[track_caller]
    fn warns_of_nothing(&self) {
        assert!(self.warnings().is_empty(), "{:?}", self.warnings());
    }
}

impl ApiRig {
    async fn routes(&self) -> Vec<RelayRoute> {
        self.config.relay_routes().await.expect("the routes are readable")
    }

    async fn policies(&self) -> Vec<TlsPolicy> {
        self.config.tls_policies().await.expect("the policies are readable")
    }
}

impl Client {
    async fn create_route(&self, members: Value) -> Answer {
        self.post(ROUTES, route_with(members)).await
    }

    async fn create_policy(&self, pattern: &str, level: &str) -> Answer {
        self.post(POLICIES, json!({ "domainPattern": pattern, "level": level })).await
    }
}

on_both_stores! {
    async fn a_route_is_managed_and_every_change_reaches_the_delivery(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let created = admin.post(ROUTES, route_with_login(json!({}))).await.is_created();
        let path = path_of(ROUTES, &created);
        assert_eq!(created.header("Location"), Some(path.as_str()));
        let expected = json!({
            "id": created.id(),
            "name": "backup",
            "host": RELAY,
            "port": 587,
            "tlsMode": "verify",
            "userName": "relay-user",
            "hasPassword": true,
            "priority": 100,
            "enabled": true,
            "domains": ["partner.example"],
            "sendingDomains": [],
            "warnings": [],
        });
        assert_eq!(created.json, expected);
        assert_eq!(admin.get(ROUTES).await.is_ok().json, json!([expected]));
        assert_eq!(admin.get(&path).await.is_ok().json, expected);

        let change = json!({
            "port": 2525,
            "password": RELAY_PASSWORD,
            "priority": 5,
            "enabled": false,
            "domains": ["*.partner.example", "Other.Example."],
        });
        let updated = admin.patch(&path, change).await.is_ok();
        assert_eq!((&updated["port"], &updated["priority"]), (&json!(2525), &json!(5)));
        assert_eq!((&updated["enabled"], &updated["hasPassword"]), (&json!(false), &json!(true)));
        assert_eq!(updated["domains"], json!(["*.partner.example", "other.example"]));

        admin.delete(&path).await.has_no_content();
        assert!(rig.routes().await.is_empty());
        admin.get(&path).await.is_problem(ErrorCode::NotFound);
        admin.delete(&path).await.is_problem(ErrorCode::NotFound);
        admin.get(&format!("{ROUTES}/not-an-id")).await.is_problem(ErrorCode::NotFound);
        assert_eq!(rig.server.route_refreshes.count(), 3);
    }

    async fn the_password_of_a_relay_is_stored_protected_and_never_shown(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let created = admin.post(ROUTES, route_with_login(json!({}))).await.is_created();
        let path = path_of(ROUTES, &created);
        let newer = format!("{RELAY_PASSWORD}-2");
        let changed = admin.patch(&path, json!({ "password": newer })).await.is_ok();
        for answer in [created, changed, admin.get(ROUTES).await, admin.get(&path).await] {
            assert!(!answer.text().contains("S3cret") && !answer.text().contains("assword\":\""), "{answer:?}");
        }

        assert_eq!(password_of(&only(rig.routes().await)), newer);
        let lines = rig.logged();
        assert!(lines.iter().all(|line| !line.contains("S3cret")));
        let id = ids::compact(rig.routes().await[0].id);
        let expected = format!(
            "Information api: Relay route backup ({id}) created by root: host {RELAY}:587, tlsMode verify, user \
             relay-user, password set, priority 100, enabled true, domains partner.example"
        );
        assert!(lines.contains(&expected), "{lines:?}");
    }

    async fn a_login_is_a_pair_and_needs_tls(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let created = admin.post(ROUTES, route_with_login(json!({}))).await.is_created();
        let path = path_of(ROUTES, &created);
        admin.patch(&path, json!({ "userName": "other" })).await.is_invalid(&["password"]);
        let changed = admin.patch(&path, json!({ "userName": "other", "password": "pw" })).await.is_ok();
        assert_eq!(changed.string("userName"), "other");
        assert_eq!(admin.patch(&path, json!({ "password": "" })).await.is_ok()["hasPassword"], true);
        assert_eq!(password_of(&only(rig.routes().await)), "pw");

        admin.patch(&path, json!({ "tlsMode": "none" })).await.is_invalid(&["tlsMode"]);
        let refused = [
            (json!({ "name": "plain", "tlsMode": "none", "userName": "u", "password": "p" }), "tlsMode"),
            (json!({ "name": "nouser", "password": "p" }), "userName"),
            (json!({ "name": "nopass", "userName": "u" }), "password"),
            (json!({ "name": "blankuser", "userName": " ", "password": "p" }), "userName"),
            (json!({ "name": "breaks", "userName": "u", "password": "a\r\nb" }), "password"),
            (json!({ "name": "control", "userName": "u\u{0}", "password": "p" }), "userName"),
        ];
        for (members, field) in refused {
            admin.create_route(members).await.is_invalid(&[field]);
        }

        let both = json!({ "removeCredentials": true, "userName": "u" });
        admin.patch(&path, both).await.is_invalid(&["removeCredentials"]);
        admin.patch(&path, json!({ "userName": "   " })).await.is_invalid(&["userName"]);
        let removed = admin.patch(&path, json!({ "removeCredentials": true })).await.is_ok();
        assert_eq!((&removed["userName"], &removed["hasPassword"]), (&Value::Null, &json!(false)));
        assert_eq!(only(rig.routes().await).password_protected, None);
        assert_eq!(admin.patch(&path, json!({ "tlsMode": "none" })).await.is_ok()["tlsMode"], "none");
        let without_login = admin.create_route(json!({ "name": "blank-user", "userName": " " })).await;
        assert!(without_login.is_created()["userName"].is_null());
    }

    async fn an_invalid_route_names_the_field(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let refused = [
            (json!({ "name": "" }), "name"),
            (json!({ "name": "direct" }), "name"),
            (json!({ "name": "has space" }), "name"),
            (json!({ "name": "n".repeat(65) }), "name"),
            (json!({ "host": "" }), "host"),
            (json!({ "host": "not a host" }), "host"),
            (json!({ "host": "*.relay.example" }), "host"),
            (json!({ "host": "relay..example" }), "host"),
            (json!({ "port": 0 }), "port"),
            (json!({ "port": 65536 }), "port"),
            (json!({ "tlsMode": "plaintext" }), "tlsMode"),
            (json!({ "priority": -1 }), "priority"),
            (json!({ "priority": 1001 }), "priority"),
            (json!({ "domains": null }), "domains"),
            (json!({ "domains": [] }), "domains"),
            (json!({ "domains": vec!["a.example"; MAX_DOMAINS + 1] }), "domains"),
            (json!({ "sendingDomains": vec!["a.example"; MAX_DOMAINS + 1] }), "sendingDomains"),
            (json!({ "sendingDomains": ["*"] }), "sendingDomains[0]"),
            (json!({ "sendingDomains": ["a.example", "*.a.example"] }), "sendingDomains[1]"),
            (json!({ "secret": "boo" }), "secret"),
        ];
        for (members, field) in refused {
            admin.create_route(members).await.is_invalid(&[field]);
        }

        assert!(rig.routes().await.is_empty());
        assert_eq!(rig.server.route_refreshes.count(), 0);
    }

    async fn a_relay_is_named_and_not_given_by_address(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let path = path_of(ROUTES, &admin.create_route(json!({})).await.is_created());
        for host in [
            "192.0.2.25",
            "[2001:db8::25]",
            "2001:db8::25",
            "127.1",
            "1",
            "2130706433",
            "mail.example.123",
        ] {
            admin.create_route(json!({ "name": "byip", "host": host })).await.is_invalid(&["host"]);
            admin.patch(&path, json!({ "host": host })).await.is_invalid(&["host"]);
        }
    }

    async fn the_domains_of_a_route_are_normalized(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let domains = json!(["Example.COM.", "example.com", "*.Corp.Example", "*"]);
        let created = admin.create_route(json!({ "domains": domains })).await.is_created();
        assert_eq!(created["domains"], json!(["example.com", "*.corp.example", "*"]));
        let domains = json!(["ok.example", "a*b.example", "192.0.2.1", "*.", ""]);
        let refused = admin.create_route(json!({ "name": "second", "domains": domains })).await;
        refused.is_invalid(&["domains[1]", "domains[2]", "domains[3]", "domains[4]"]);
    }

    async fn a_relay_can_be_the_only_way_out_for_the_mail_of_some_domains(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let members = json!({ "domains": ["*"], "sendingDomains": ["Home.Example.", "home.example"] });
        let created = admin.create_route(members).await.is_created();
        assert_eq!(created["sendingDomains"], json!(["home.example"]));
        created.warns_of(&["home.example", "never directly"]);
        assert!(rig.logged().iter().any(|line| line.ends_with("domains *, only for mail of home.example")));
        let path = path_of(ROUTES, &created);
        let moved = admin.patch(&path, json!({ "priority": 3 })).await;
        assert_eq!(moved.is_ok()["sendingDomains"], json!(["home.example"]));
        assert_eq!(admin.patch(&path, json!({ "sendingDomains": [] })).await.is_ok()["sendingDomains"], json!([]));
    }

    async fn route_names_are_unique_ignoring_case(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let first = path_of(ROUTES, &admin.create_route(json!({ "name": "Backup" })).await.is_created());
        admin.create_route(json!({ "name": "BACKUP" })).await.is_invalid(&["name"]);
        assert_eq!(admin.patch(&first, json!({ "name": "Backup" })).await.is_ok()["name"], "Backup");
        let other = path_of(ROUTES, &admin.create_route(json!({ "name": "other" })).await.is_created());
        admin.patch(&other, json!({ "name": "backup" })).await.is_invalid(&["name"]);
    }

    async fn the_port_follows_the_tls_mode(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let implicit = json!({ "name": "tls465", "host": "SMTP.Relay.Example.", "tlsMode": "implicit" });
        let created = admin.create_route(implicit).await.is_created();
        assert_eq!((&created["port"], &created["host"]), (&json!(465), &json!(RELAY)));
        let created = admin.create_route(json!({ "name": "tls587" })).await.is_created();
        assert_eq!((&created["port"], &created["tlsMode"]), (&json!(587), &json!("verify")));
        rig.config.upsert_relay_route(&stored_route("legacy", "StartTls")).await.expect("the route is saved");
        let list = admin.get(ROUTES).await.is_ok();
        let legacy = items_of(&list.json).iter().find(|route| route["name"] == "legacy");
        assert_eq!(legacy.expect("the stored route")["tlsMode"], "starttls");
    }

    async fn a_stored_login_moves_only_with_its_password(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let path = path_of(ROUTES, &admin.post(ROUTES, route_with_login(json!({}))).await.is_created());
        let before = rig.routes().await;
        for change in [
            json!({ "host": "other.relay.example" }),
            json!({ "port": 2525 }),
            json!({ "tlsMode": "required" }),
            json!({ "tlsMode": "implicit" }),
        ] {
            admin.patch(&path, change).await.is_invalid(&["password"]);
        }

        assert_eq!(rig.routes().await, before);
        let change = json!({ "host": "other.relay.example", "port": 2525, "password": "typed-again" });
        let moved = admin.patch(&path, change).await.is_ok();
        assert_eq!((&moved["host"], &moved["port"]), (&json!("other.relay.example"), &json!(2525)));
        assert_eq!(password_of(&only(rig.routes().await)), "typed-again");

        let in_place =
            json!({ "name": "renamed", "priority": 7, "enabled": false, "domains": ["x.example"] });
        admin.patch(&path, in_place).await.is_ok();
        admin.patch(&path, json!({ "removeCredentials": true })).await.is_ok();
        let elsewhere = json!({ "host": "third.relay.example", "tlsMode": "starttls" });
        admin.patch(&path, elsewhere).await.is_ok();
    }

    async fn a_relay_at_a_loopback_address_gets_a_warning(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        rig.server.dns.address("loop.relay.example", "127.0.0.1");
        rig.server.dns.address("real.relay.example", "192.0.2.25");
        let setting = "Delivery:AllowPrivateMxAddresses";
        let on_this_machine = json!({ "name": "loop", "host": "loop.relay.example" });
        admin.create_route(on_this_machine).await.is_created().warns_of(&[setting]);
        let real = admin.create_route(json!({ "name": "real", "host": "real.relay.example" })).await.is_created();
        real.warns_of_nothing();
        let moved = admin.patch(&path_of(ROUTES, &real), json!({ "host": "loop.relay.example" })).await.is_ok();
        moved.warns_of(&[setting]);
        assert!(!admin.get(ROUTES).await.is_ok().text().contains(setting));
    }

    async fn a_relay_may_be_local_when_the_operator_allows_it(store) {
        let rig = ApiRig::with(store, with_settings(&[("Delivery:AllowPrivateMxAddresses", "true")])).await;
        rig.server.dns.address("loop.relay.example", "127.0.0.1");
        let created = rig.signed_in("root").await.create_route(json!({ "host": "loop.relay.example" })).await;
        created.is_created().warns_of_nothing();
    }

    async fn weak_routes_carry_warnings(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let weak = json!({ "name": "r1", "tlsMode": "required", "domains": ["*"] });
        let created = admin.post(ROUTES, route_with_login(weak)).await.is_created();
        assert_eq!(created.warnings().len(), 2);
        created.warns_of(&["not validated", "impostor"]);
        created.warns_of(&["every recipient domain"]);
        let opportunistic = route_with_login(json!({ "name": "r2", "tlsMode": "starttls" }));
        admin.post(ROUTES, opportunistic).await.is_created().warns_of(&["impostor"]);
        admin.create_route(json!({ "name": "r3", "tlsMode": "none" })).await.is_created().warns_of(&["plaintext"]);
        let strong = route_with_login(json!({ "name": "strong" }));
        admin.post(ROUTES, strong).await.is_created().warns_of_nothing();
    }

    async fn the_number_of_routes_and_policies_is_limited(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        for number in 0..MAX_ROUTES {
            let route = stored_route(&format!("r{number}"), "verify");
            rig.config.upsert_relay_route(&route).await.expect("the route is saved");
        }

        for number in 0..MAX_POLICIES {
            let domain_pattern = format!("d{number}.example");
            let policy = TlsPolicy { id: ids::new_id(), domain_pattern, level: TlsPolicyLevel::May };
            rig.config.upsert_tls_policy(&policy).await.expect("the policy is saved");
        }

        admin.create_route(json!({ "name": "one-too-many" })).await.is_invalid(&["name"]);
        admin.create_policy("one-too-many.example", "may").await.is_invalid(&["domainPattern"]);
    }

    async fn a_policy_is_managed_and_every_change_reaches_the_delivery(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let created = admin.create_policy("  *.Bank.Example. ", "verify").await.is_created();
        let path = path_of(POLICIES, &created);
        assert_eq!(created.header("Location"), Some(path.as_str()));
        assert_eq!((created.string("domainPattern"), created.string("level")), ("*.bank.example", "verify"));
        assert_eq!(only(rig.policies().await).level, TlsPolicyLevel::Verify);
        assert_eq!(admin.get(POLICIES).await.is_ok().json, json!([created.json]));
        assert_eq!(admin.get(&path).await.is_ok().json, created.json);

        let updated = admin.patch(&path, json!({ "level": "encrypt" })).await.is_ok();
        assert_eq!((updated.string("domainPattern"), updated.string("level")), ("*.bank.example", "encrypt"));
        let moved = admin.patch(&path, json!({ "domainPattern": "bank.example" })).await.is_ok();
        assert_eq!((moved.string("domainPattern"), moved.string("level")), ("bank.example", "encrypt"));
        admin.delete(&path).await.has_no_content();
        assert!(rig.policies().await.is_empty());
        admin.get(&path).await.is_problem(ErrorCode::NotFound);
        admin.delete(&path).await.is_problem(ErrorCode::NotFound);
        assert_eq!(rig.server.route_refreshes.count(), 4);
    }

    async fn an_invalid_policy_names_the_field(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        for pattern in ["", "a b.example", "a*.example", "192.0.2.1"] {
            admin.create_policy(pattern, "may").await.is_invalid(&["domainPattern"]);
        }

        for level in ["required", ""] {
            admin.create_policy("ok.example", level).await.is_invalid(&["level"]);
        }

        let first = path_of(POLICIES, &admin.create_policy("a.example", "may").await.is_created());
        admin.create_policy("A.EXAMPLE", "verify").await.is_invalid(&["domainPattern"]);
        let second = path_of(POLICIES, &admin.create_policy("b.example", "may").await.is_created());
        admin.patch(&second, json!({ "domainPattern": "a.example" })).await.is_invalid(&["domainPattern"]);
        let same = json!({ "domainPattern": "a.example", "level": "verify" });
        assert_eq!(admin.patch(&first, same).await.is_ok()["level"], "verify");
    }

    async fn turning_all_tls_off_must_be_meant(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        admin.create_policy("*", "none").await.is_invalid(&["acknowledgeInsecure"]);
        let hesitant = json!({ "domainPattern": "*", "level": "none", "acknowledgeInsecure": false });
        admin.post(POLICIES, hesitant).await.is_invalid(&["acknowledgeInsecure"]);
        assert!(rig.policies().await.is_empty());

        admin.create_policy("legacy.example", "none").await.is_created();
        let every = path_of(POLICIES, &admin.create_policy("*", "verify").await.is_created());
        admin.patch(&every, json!({ "level": "none" })).await.is_invalid(&["acknowledgeInsecure"]);
        assert_eq!(admin.get(&every).await.is_ok()["level"], "verify");
        let meant = json!({ "level": "none", "acknowledgeInsecure": true });
        assert_eq!(admin.patch(&every, meant).await.is_ok()["level"], "none");
        assert_eq!(admin.patch(&every, json!({})).await.is_ok()["level"], "none");

        let warnings = rig.log.at(LogLevel::Warning);
        let is_logged = |texts: [&str; 2]| warnings.iter().any(|entry| texts.iter().all(|t| entry.message.contains(t)));
        assert!(is_logged(["TLS policy legacy.example (", "created by root: level none"]));
        assert!(is_logged(["TLS policy * (", "updated by root: level none"]));
        assert!(!is_logged(["TLS policy", "level verify"]));
    }

    async fn policies_carry_warnings_about_their_reach(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let off = admin.create_policy("legacy.example", "none").await.is_created();
        off.warns_of(&["MTA-STS and DANE are not consulted"]);
        admin.create_policy("*", "verify").await.is_created().warns_of(&["every destination"]);
        admin.create_policy("fine.example", "encrypt").await.is_created().warns_of_nothing();

        let below = admin.create_policy("*.bank.example", "verify").await.is_created();
        below.warns_of(&["not bank.example itself"]);
        admin.create_policy("bank.example", "verify").await.is_created().warns_of_nothing();
        admin.get(&path_of(POLICIES, &below)).await.is_ok().warns_of_nothing();
    }

    async fn a_wildcard_route_says_it_leaves_the_domain_out(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let below = admin.create_route(json!({ "domains": ["*.corp.example"] })).await.is_created();
        below.warns_of(&["not corp.example itself"]);
        let both = json!({ "name": "both", "domains": ["*.corp.example", "corp.example"] });
        admin.create_route(both).await.is_created().warns_of_nothing();
    }

    async fn a_relay_and_a_strict_policy_warn_of_each_other(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let policy = admin.create_policy("partner.example", "verify").await.is_created();
        policy.warns_of_nothing();
        let policy = path_of(POLICIES, &policy);
        let route = admin.create_route(json!({})).await.is_created();
        route.warns_of(&["partner.example (verify)", "direct delivery only", "MTA-STS and DANE"]);
        admin.get(&policy).await.is_ok().warns_of(&["relay route backup", "not to the hop to the relay"]);

        admin.create_policy("other.example", "may").await.is_created().warns_of_nothing();
        admin.patch(&path_of(ROUTES, &route), json!({ "enabled": false })).await.is_ok();
        admin.get(&policy).await.is_ok().warns_of_nothing();
    }

    async fn routing_is_for_administrators(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let route = path_of(ROUTES, &admin.create_route(json!({})).await.is_created());
        let policy = path_of(POLICIES, &admin.create_policy("a.example", "may").await.is_created());
        let before = (rig.routes().await, rig.policies().await);
        for client in [rig.signed_in("alice").await, rig.acme_key().await] {
            for path in [ROUTES, POLICIES, &route, &policy] {
                client.get(path).await.is_problem(ErrorCode::Forbidden);
            }

            client.delete(&route).await.is_problem(ErrorCode::Forbidden);
            client.delete(&policy).await.is_problem(ErrorCode::Forbidden);
            client.create_route(json!({ "name": "x" })).await.is_problem(ErrorCode::Forbidden);
            client.patch(&policy, json!({ "level": "none" })).await.is_problem(ErrorCode::Forbidden);
        }

        for path in [ROUTES, POLICIES, &route, &policy] {
            rig.anonymous().get(path).await.is_problem(ErrorCode::Unauthorized);
        }

        let without_token = admin.without_csrf_token();
        without_token.create_route(json!({ "name": "x" })).await.is_problem(ErrorCode::Forbidden);
        without_token.create_policy("b.example", "may").await.is_problem(ErrorCode::Forbidden);
        assert_eq!((rig.routes().await, rig.policies().await), before);
        assert_eq!(rig.server.route_refreshes.count(), 2);
    }
}
