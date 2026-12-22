use eggmail_core::ids;
use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_server::error::Result;
use eggmail_server::secrets::key_ring::SecretKeyRing;
use eggmail_server::secrets::key_wrapping::KeyWrapper;
use eggmail_server::settings::delivery::{RelaySettings, RelayTlsMode};
use eggmail_server::startup::relay_route::{self, DEFAULT_PRIORITY, ROUTE_NAME, route_id};
use eggmail_storage::records::RelayRoute;

use crate::stores::{TestStore, only};

const PASSWORD: &str = "relay secret";

fn relay(address: &str) -> RelaySettings {
    RelaySettings { address: Some(address.to_owned()), ..RelaySettings::default() }
}

fn with_login(address: &str, password: &str) -> RelaySettings {
    RelaySettings { user: Some(" mailer ".to_owned()), password: Some(password.to_owned()), ..relay(address) }
}

async fn key_ring(store: &TestStore) -> SecretKeyRing {
    let ring = SecretKeyRing::open(&store.config, &KeyWrapper::Unprotected, &*store.clock).await;
    ring.unwrap_or_else(|problem| panic!("{problem}"))
}

async fn apply(store: &TestStore, relay: &RelaySettings) -> Result<()> {
    relay_route::apply(relay, &store.config, &key_ring(store).await, &*store.log).await
}

async fn problem(store: &TestStore, relay: &RelaySettings) -> String {
    apply(store, relay).await.expect_err("the relay is refused").to_string()
}

async fn routes(store: &TestStore) -> Vec<RelayRoute> {
    store.config.relay_routes().await.expect("the routes are readable")
}

async fn password_of(store: &TestStore, route: &RelayRoute) -> Vec<u8> {
    let protected = route.password_protected.as_deref().expect("a password is stored");
    key_ring(store).await.unprotect(protected, SecretPurpose::RelayPassword).expect("the password opens")
}

on_both_stores! {
    async fn a_relay_becomes_a_route_for_every_domain(store) {
        apply(&store, &with_login("SMTP.Relay.example.:587", PASSWORD)).await.expect("the route is made");
        let route = only(routes(&store).await);
        assert_eq!((route.id, route.name.as_str()), (route_id(), ROUTE_NAME));
        assert_eq!((route.host.as_str(), route.port, route.tls_mode.as_str()), ("smtp.relay.example", 587, "verify"));
        assert_eq!(route.user_name.as_deref(), Some("mailer"));
        assert_eq!((route.priority, route.enabled), (DEFAULT_PRIORITY, true));
        assert_eq!(route.domains, ["*"]);
        assert_eq!(password_of(&store, &route).await, PASSWORD.as_bytes());
        let logged = store.logged();
        assert!(logged.iter().any(|line| line.contains("created") && line.contains("smtp.relay.example:587")));
        assert!(logged.iter().all(|line| !line.contains(PASSWORD)), "{logged:?}");
    }

    async fn the_tls_mode_follows_the_port_unless_one_is_chosen(store) {
        let chosen = |mode| RelaySettings { tls_mode: Some(mode), ..relay("relay.example:587") };
        let cases = [
            (relay("relay.example:465"), "implicit"),
            (relay("relay.example:587"), "verify"),
            (relay("relay.example:2525"), "verify"),
            (chosen(RelayTlsMode::Required), "required"),
            (chosen(RelayTlsMode::None), "none"),
        ];
        for (settings, expected) in cases {
            apply(&store, &settings).await.expect("the route is saved");
            let route = only(routes(&store).await);
            assert_eq!(route.tls_mode, expected);
            assert_eq!((route.user_name, route.password_protected), (None, None));
        }
    }

    async fn a_restart_changes_nothing(store) {
        let settings = with_login("relay.example:587", PASSWORD);
        apply(&store, &settings).await.expect("the route is made");
        let before = routes(&store).await;
        apply(&store, &settings).await.expect("nothing to do");
        assert_eq!(routes(&store).await, before);
        assert_eq!(store.logged().iter().filter(|line| line.contains(ROUTE_NAME)).count(), 1);
    }

    async fn a_changed_relay_keeps_what_an_administrator_chose(store) {
        apply(&store, &with_login("relay.example:587", PASSWORD)).await.expect("the route is made");
        let mut route = only(routes(&store).await);
        route.priority = 7;
        route.enabled = false;
        route.domains = vec!["one.example".to_owned()];
        store.config.upsert_relay_route(&route).await.expect("the route is saved");
        apply(&store, &with_login("other.example:465", "another secret")).await.expect("the route is updated");
        let changed = only(routes(&store).await);
        assert_eq!((changed.id, changed.priority, changed.enabled), (route.id, 7, false));
        assert_eq!(changed.domains, ["one.example"]);
        assert_eq!((changed.host.as_str(), changed.tls_mode.as_str()), ("other.example", "implicit"));
        assert_eq!(password_of(&store, &changed).await, b"another secret");
    }

    async fn a_removed_relay_takes_only_its_own_route_away(store) {
        apply(&store, &relay("relay.example:587")).await.expect("the route is made");
        let own = RelayRoute {
            id: ids::new_id(),
            name: "made in the dashboard".to_owned(),
            ..only(routes(&store).await)
        };
        store.config.upsert_relay_route(&own).await.expect("the route is saved");
        apply(&store, &RelaySettings::default()).await.expect("the route is removed");
        assert_eq!(only(routes(&store).await), own);
        assert!(store.logged().iter().any(|line| line.contains("was removed")));
        apply(&store, &RelaySettings::default()).await.expect("nothing to do");
    }

    async fn a_route_of_the_same_name_made_by_hand_is_not_touched(store) {
        apply(&store, &relay("relay.example:587")).await.expect("the route is made");
        let route = only(routes(&store).await);
        store.config.delete_relay_route(route.id).await.expect("the route is deleted");
        let by_hand = RelayRoute { id: ids::new_id(), name: ROUTE_NAME.to_uppercase(), ..route };
        store.config.upsert_relay_route(&by_hand).await.expect("the route is saved");
        let problem = problem(&store, &relay("other.example:587")).await;
        assert!(problem.contains("did not create"), "{problem}");
        apply(&store, &RelaySettings::default()).await.expect("nothing to do");
        assert_eq!(only(routes(&store).await), by_hand);
    }
}

on_sqlite_store! {
    async fn a_password_file_is_trimmed_and_must_hold_something(store) {
        let with_file = |file| RelaySettings {
            user: Some("mailer".to_owned()),
            password_file: Some(file),
            ..relay("relay.example:587")
        };
        let file = store.write_file("relay.txt", format!("{PASSWORD}\r\n"));
        apply(&store, &with_file(file)).await.expect("the route is made");
        assert_eq!(password_of(&store, &only(routes(&store).await)).await, PASSWORD.as_bytes());
        let missing = problem(&store, &with_file(store.directory().join("missing.txt"))).await;
        assert!(missing.contains("missing.txt") && missing.contains("cannot be read"), "{missing}");
        let empty = problem(&store, &with_file(store.write_file("empty.txt", "\n"))).await;
        assert!(empty.contains("is empty"), "{empty}");
    }
}
