use std::sync::Arc;

use axum::Router;
use eggmail_server::domains::mta_sts_policy::{MtaStsPolicy, PATH};
use eggmail_server::web::policy_host::PolicyHost;
use eggmail_server::web::{SiteParts, site};
use eggmail_storage::records::DomainStatus;
use http::{Method, StatusCode};

use crate::api_rig::{Answer, ApiRig, Client};
use crate::settings_rig::valid;
use crate::stores::{SECOND, TestStore};
use crate::web_site::Pages;

const POLICY: &str = "version: STSv1\r\nmode: testing\r\nmx: mta.mail.test\r\nmax_age: 604800\r\n";
const POLICY_HOST: &str = "mta-sts.example.com";
const STRANGER: &str = "mta-sts.stranger.test";

struct PolicyRig {
    api: ApiRig,
    site: Router,
}

impl PolicyRig {
    async fn new(store: TestStore) -> Self {
        Self::with(store, &[("Domains:MtaStsMode", "Testing")]).await
    }

    async fn with(store: TestStore, settings: &[(&str, &str)]) -> Self {
        let api = ApiRig::new(store).await;
        let settings = valid(&[settings, &[("Hostname", "mta.mail.test")]].concat());
        let policy = MtaStsPolicy::of_settings(&settings.domains, Some("mta.mail.test"));
        let policy_host =
            policy.map(|policy| PolicyHost::new(&policy, api.config.clone(), api.clock.clone(), api.log.clone()));
        let site = site(SiteParts {
            api: api.server.router(),
            dashboard: Pages::new().files,
            policy_host,
            mail_servers: None,
            origin: None,
            clock: Arc::clone(&api.clock) as _,
        });
        Self { api, site }
    }

    fn asking(&self, host: &str) -> Client {
        self.api.anonymous().through(&self.site).with("Host", host)
    }

    async fn policy_at(&self, host: &str) -> Answer {
        self.asking(host).get(PATH).await
    }
}

fn is_a_page(answer: &Answer) -> bool {
    answer.header("Content-Type") == Some("text/html; charset=utf-8")
}

on_both_stores! {
    async fn a_registered_domain_gets_the_policy_file(store) {
        let rig = PolicyRig::new(store).await;
        let answer = rig.policy_at(POLICY_HOST).await.is_ok();
        assert_eq!(answer.text(), POLICY);
        assert_eq!(answer.header("Content-Type"), Some("text/plain; charset=utf-8"));
        assert_eq!(answer.header("Content-Length"), Some(POLICY.len().to_string().as_str()));
        assert_eq!(answer.header("X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(answer.header("Cache-Control"), Some("public, max-age=300"));
        assert_eq!(answer.header("Content-Security-Policy"), None);
        assert_eq!(answer.header("Strict-Transport-Security"), None);

        let encrypted = rig.asking(POLICY_HOST).over_https().get(PATH).await.is_ok();
        assert_eq!(encrypted.header("Strict-Transport-Security"), Some("max-age=31536000"));
    }

    async fn a_domain_registered_later_is_known_within_half_a_minute(store) {
        let rig = PolicyRig::new(store).await;
        rig.policy_at("mta-sts.later.example").await.has_status(StatusCode::NOT_FOUND);
        rig.api.add_domain(&rig.api.acme, "later.example", DomainStatus::Pending).await;
        rig.api.clock.advance(31 * SECOND);
        assert_eq!(rig.policy_at("mta-sts.later.example").await.is_ok().text(), POLICY);
    }
}

on_sqlite_store! {
    async fn the_mode_and_the_mail_servers_follow_the_settings(store) {
        let settings = [
            ("Domains:MtaStsMode", "Enforce"),
            ("Domains:MtaStsMx:0", "mx1.mail.test"),
            ("Domains:MtaStsMx:1", "*.mx.mail.test"),
            ("Domains:MtaStsMaxAge", "30.00:00:00"),
        ];
        let rig = PolicyRig::with(store, &settings).await;
        let expected =
            "version: STSv1\r\nmode: enforce\r\nmx: mx1.mail.test\r\nmx: *.mx.mail.test\r\nmax_age: 2592000\r\n";
        assert_eq!(rig.policy_at(POLICY_HOST).await.is_ok().text(), expected);
    }

    async fn the_policy_none_is_served_so_senders_forget_an_enforced_one(store) {
        let rig = PolicyRig::with(store, &[("Domains:MtaStsMode", "None")]).await;
        assert!(rig.policy_at(POLICY_HOST).await.is_ok().text().contains("mode: none\r\n"));
    }

    async fn nothing_is_served_when_the_mode_is_off(store) {
        let rig = PolicyRig::with(store, &[("Domains:MtaStsMode", "Off")]).await;
        assert!(is_a_page(&rig.policy_at(POLICY_HOST).await.is_ok()));
    }

    async fn the_host_may_have_a_port_a_trailing_dot_and_any_case(store) {
        let rig = PolicyRig::new(store).await;
        for host in ["MTA-STS.Example.COM:8443", "mta-sts.example.com.", "mta-sts.example.com.:443"] {
            assert_eq!(rig.policy_at(host).await.is_ok().text(), POLICY, "{host}");
        }
    }

    async fn an_unknown_domain_has_no_policy(store) {
        let rig = PolicyRig::new(store).await;
        for host in [STRANGER, "mta-sts.com", "mta-sts.sub.example.com"] {
            let answer = rig.policy_at(host).await.has_status(StatusCode::NOT_FOUND);
            assert!(answer.body.is_empty(), "{host}: {answer:?}");
        }
    }

    async fn a_policy_host_serves_nothing_but_the_policy(store) {
        let rig = PolicyRig::new(store).await;
        for path in ["/", "/api/v1/session", "/api/v1/capabilities", "/.well-known/security.txt"] {
            let answer = rig.asking(POLICY_HOST).get(path).await.has_status(StatusCode::NOT_FOUND);
            assert!(answer.body.is_empty(), "{path}: {answer:?}");
        }

        for (host, path) in [("mail.example.com", "/"), ("mta.mail.test", PATH), ("xmta-sts.example.com", "/")] {
            assert!(is_a_page(&rig.asking(host).get(path).await.is_ok()), "{host}{path}");
        }
    }

    async fn the_policy_can_only_be_read(store) {
        let rig = PolicyRig::new(store).await;
        let head = rig.asking(POLICY_HOST).send(Method::HEAD, PATH, None, bytes::Bytes::new()).await.is_ok();
        assert_eq!(head.header("Content-Length"), Some(POLICY.len().to_string().as_str()));
        for method in [Method::POST, Method::PUT, Method::DELETE] {
            let answer = rig.asking(POLICY_HOST).send(method, PATH, None, bytes::Bytes::new()).await;
            let answer = answer.has_status(StatusCode::METHOD_NOT_ALLOWED);
            assert_eq!(answer.header("Allow"), Some("GET, HEAD"));
        }
    }

    async fn probes_and_certificate_challenges_are_answered_on_every_host(store) {
        let rig = PolicyRig::new(store).await;
        for host in [POLICY_HOST, STRANGER] {
            for path in ["/healthz", "/readyz"] {
                rig.asking(host).get(path).await.is_ok();
            }

            let challenge = rig.asking(host).get("/.well-known/acme-challenge/some-token").await.is_ok();
            assert!(is_a_page(&challenge), "{host}");
        }
    }
}
