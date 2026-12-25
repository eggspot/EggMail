use std::path::Path;
use std::sync::Arc;

use axum::Router;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::settings::mail_clients::MailServers;
use eggmail_server::web::dashboard::DashboardFiles;
use eggmail_server::web::{SECURITY_CONTACT_PATH, SiteParts, site};
use http::{Method, StatusCode};
use serde_json::json;
use tempfile::TempDir;

use crate::api_rig::{ApiRig, Client};
use crate::stores::TestStore;

const SHELL: &str = "<!doctype html><title>shell</title>";
const SCRIPT: &str = "console.log(1)";
const WEBMAIL: &str = "<!doctype html><title>webmail</title>";
const FRAME: &str = "<!doctype html><title>message</title>";
pub(crate) const NOT_FOR_VISITORS: &str = "kept outside the pages";
const CHECKED_EVERY_TIME: Option<&str> = Some("no-cache");

pub(crate) struct Pages {
    directory: TempDir,
    pub(crate) files: DashboardFiles,
}

impl Pages {
    pub(crate) fn new() -> Self {
        let directory = tempfile::tempdir().expect("a temporary directory can be made");
        let write = |path: &str, content: &str| {
            let path = directory.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a file is in a directory")).expect("the directory is made");
            std::fs::write(path, content).expect("the file is written");
        };
        write("secret.txt", NOT_FOR_VISITORS);
        write("wwwroot/index.html", SHELL);
        write("wwwroot/favicon.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
        write("wwwroot/assets/index-abc123.js", SCRIPT);
        write("wwwroot/mail/index.html", WEBMAIL);
        write("wwwroot/mail/assets/index-def456.js", SCRIPT);
        write("wwwroot/mail/frames/message.html", FRAME);
        write("wwwroot/mail/frames/message-with-images.html", FRAME);
        let files = DashboardFiles::load(&directory.path().join("wwwroot")).expect("the pages can be read");
        assert!(files.has_pages());
        Self { directory, files }
    }

    fn into_files(self) -> DashboardFiles {
        self.directory.close().expect("the directory can be removed");
        self.files
    }
}

pub(crate) fn site_of(rig: &ApiRig, dashboard: DashboardFiles) -> Router {
    site_with(rig, dashboard, None)
}

pub(crate) fn site_with(rig: &ApiRig, dashboard: DashboardFiles, mail_servers: Option<MailServers>) -> Router {
    let (api, clock) = (rig.server.router(), Arc::clone(&rig.clock) as _);
    site(SiteParts { api, dashboard, policy_host: None, mail_servers, origin: None, clock })
}

struct SiteRig {
    api: ApiRig,
    site: Router,
}

impl SiteRig {
    async fn new(store: TestStore) -> Self {
        let api = ApiRig::new(store).await;
        let site = site_of(&api, Pages::new().into_files());
        Self { api, site }
    }

    fn visitor(&self) -> Client {
        self.api.anonymous().through(&self.site)
    }

    async fn signed_in(&self, name: &str) -> Client {
        self.api.signed_in(name).await.through(&self.site)
    }
}

on_sqlite_store! {
    async fn every_answer_carries_the_strict_headers(store) {
        let rig = SiteRig::new(store).await;
        let (visitor, alice) = (rig.visitor(), rig.signed_in("alice").await);
        let answers = [
            visitor.get("/").await.is_ok(),
            visitor.get("/domains/anything").await.is_ok(),
            visitor.get("/mail/").await.is_ok(),
            visitor.get("/mail/settings/import").await.is_ok(),
            visitor.get("/mail/frames/missing.html").await.has_status(StatusCode::NOT_FOUND),
            visitor.get("/assets/index-abc123.js").await.is_ok(),
            visitor.get("/assets/missing.js").await.has_status(StatusCode::NOT_FOUND),
            visitor.get("/api/v1/capabilities").await.is_ok(),
            visitor.get("/api/v1/domains").await.is_problem(ErrorCode::Unauthorized),
            visitor.sign_in("alice", "wrong").await.is_problem(ErrorCode::Unauthorized),
            alice.get("/api/v1/domains").await.is_ok(),
            alice.get("/api/v1/domains/ffffffffffffffffffffffffffffffff").await.is_problem(ErrorCode::NotFound),
            alice.post("/api/v1/domains", json!({ "name": "bad name" })).await.is_problem(ErrorCode::ValidationFailed),
            alice.get("/api/v1/admin/tenants").await.is_problem(ErrorCode::Forbidden),
            visitor.get("/healthz").await.is_ok(),
            visitor.get("/readyz").await.is_ok(),
            visitor.get(SECURITY_CONTACT_PATH).await.is_ok(),
        ];
        for answer in answers {
            let policy = answer.header("Content-Security-Policy").expect("a content security policy");
            for directive in [
                "default-src 'self'",
                "script-src 'self'",
                "style-src 'self'",
                "connect-src 'self'",
                "base-uri 'none'",
                "form-action 'self'",
                "frame-ancestors 'none'",
                "object-src 'none'",
            ] {
                assert!(policy.split("; ").any(|part| part == directive), "{directive}: {answer:?}");
            }

            for loophole in ["unsafe", "*", "http:", "https:"] {
                assert!(!policy.contains(loophole), "{loophole}: {answer:?}");
            }

            assert_eq!(answer.header("X-Content-Type-Options"), Some("nosniff"), "{answer:?}");
            assert_eq!(answer.header("X-Frame-Options"), Some("DENY"), "{answer:?}");
            assert_eq!(answer.header("Referrer-Policy"), Some("no-referrer"), "{answer:?}");
            assert_eq!(answer.header("Cross-Origin-Opener-Policy"), Some("same-origin"), "{answer:?}");
            assert_eq!(answer.header("Strict-Transport-Security"), None, "{answer:?}");
        }
    }

    async fn encrypted_answers_ask_the_browser_to_stay_with_https(store) {
        let rig = SiteRig::new(store).await;
        for path in ["/", "/api/v1/capabilities", "/healthz"] {
            let answer = rig.visitor().over_https().get(path).await.is_ok();
            assert_eq!(answer.header("Strict-Transport-Security"), Some("max-age=31536000"), "{path}");
        }
    }

    async fn the_security_contact_is_private_and_expires_in_the_future(store) {
        let rig = SiteRig::new(store).await;
        let answer = rig.visitor().get(SECURITY_CONTACT_PATH).await.is_ok();
        assert_eq!(answer.header("Content-Type"), Some("text/plain; charset=utf-8"));
        let expected = [
            "Contact: https://github.com/eggspot/EggMail/security/advisories/new",
            "Expires: 2027-04-10T00:00:00Z",
            "Policy: https://github.com/eggspot/EggMail/blob/main/SECURITY.md",
            "Preferred-Languages: en",
        ];
        assert_eq!(answer.text().lines().collect::<Vec<_>>(), expected);
    }

    async fn an_asset_is_kept_by_the_browser_and_a_page_is_checked_every_time(store) {
        let rig = SiteRig::new(store).await;
        let script = rig.visitor().get("/assets/index-abc123.js").await.is_ok();
        assert_eq!(script.text(), SCRIPT);
        assert_eq!(script.header("Cache-Control"), Some("public, max-age=31536000, immutable"));
        assert_eq!(script.header("Content-Type"), Some("text/javascript; charset=utf-8"));

        let icon = rig.visitor().get("/favicon.svg").await.is_ok();
        assert_eq!(icon.header("Cache-Control"), CHECKED_EVERY_TIME);
        assert_eq!(icon.header("Content-Type"), Some("image/svg+xml"));

        for path in ["/", "/index.html", "/domains/0123456789abcdef0123456789abcdef", "/admin/storage", "/?a=b"] {
            let page = rig.visitor().get(path).await.is_ok();
            assert_eq!(page.text(), SHELL, "{path}");
            assert_eq!(page.header("Cache-Control"), CHECKED_EVERY_TIME, "{path}");
            assert_eq!(page.header("Content-Type"), Some("text/html; charset=utf-8"), "{path}");
        }
    }

    async fn every_page_of_the_webmail_is_the_webmail(store) {
        let rig = SiteRig::new(store).await;
        for path in ["/mail", "/mail/", "/mail/0123456789abcdef0123456789abcdef/inbox", "/mail/connect-ai?state=x"] {
            let page = rig.visitor().get(path).await.is_ok();
            assert_eq!(page.text(), WEBMAIL, "{path}");
            assert_eq!(page.header("Cache-Control"), CHECKED_EVERY_TIME, "{path}");
        }

        assert_eq!(rig.visitor().get("/mailboxes").await.is_ok().text(), SHELL);
        let script = rig.visitor().get("/mail/assets/index-def456.js").await.is_ok();
        assert_eq!(script.header("Cache-Control"), Some("public, max-age=31536000, immutable"));
        for path in ["/mail/assets/missing.js", "/mail/frames/missing.html"] {
            rig.visitor().get(path).await.has_status(StatusCode::NOT_FOUND);
        }
    }

    async fn the_frame_of_a_message_shows_its_style_and_runs_nothing(store) {
        let rig = SiteRig::new(store).await;
        for (path, images) in [
            ("/mail/frames/message.html", "img-src blob: data:"),
            ("/mail/frames/message-with-images.html", "img-src blob: data: https: http:"),
        ] {
            let answer = rig.visitor().get(path).await.is_ok();
            let policies: Vec<_> = answer.headers.get_all("Content-Security-Policy").iter().collect();
            assert_eq!(policies.len(), 1, "{policies:?}");
            let policy = policies[0].to_str().expect("a policy is text");
            let mut directives: Vec<_> = policy.split("; ").collect();
            directives.sort_unstable();
            let expected = [
                "base-uri 'none'",
                "default-src 'none'",
                "form-action 'none'",
                "frame-ancestors 'self'",
                images,
                "style-src 'unsafe-inline'",
            ];
            assert_eq!(directives, expected, "{path}");
            assert_eq!(answer.header("X-Frame-Options"), Some("SAMEORIGIN"), "{path}");
            assert_eq!(answer.header("Referrer-Policy"), Some("no-referrer"), "{path}");
        }
    }

    async fn an_unchanged_page_is_not_sent_again(store) {
        let rig = SiteRig::new(store).await;
        let tag = rig.visitor().get("/").await.is_ok().header("ETag").expect("a page has a tag").to_owned();
        for known in [tag.clone(), format!("W/{tag}"), format!("\"other\", {tag}")] {
            let answer = rig.visitor().with("If-None-Match", &known).get("/").await;
            let answer = answer.has_status(StatusCode::NOT_MODIFIED);
            assert!(answer.body.is_empty());
            assert_eq!(answer.header("ETag"), Some(tag.as_str()));
        }

        rig.visitor().with("If-None-Match", "\"other\"").get("/").await.is_ok();
    }

    async fn paths_of_the_server_never_answer_with_a_page(store) {
        let rig = SiteRig::new(store).await;
        rig.visitor().get("/api/v1/nothing").await.is_problem(ErrorCode::NotFound);
        for path in ["/api/v2/anything", "/api/", "/assets/missing.js"] {
            let answer = rig.visitor().get(path).await.has_status(StatusCode::NOT_FOUND);
            assert!(answer.body.is_empty(), "{path}: {answer:?}");
        }

        let answer = rig.visitor().send_json(Method::POST, "/domains", "{}").await;
        answer.has_status(StatusCode::METHOD_NOT_ALLOWED);
    }

    async fn a_server_without_pages_still_answers_the_api(store) {
        let api = ApiRig::new(store).await;
        let nothing = DashboardFiles::load(Path::new("no/such/directory")).expect("no pages are not a problem");
        assert!(!nothing.has_pages());
        let site = site_of(&api, nothing);
        let visitor = api.anonymous().through(&site);
        visitor.get("/").await.has_status(StatusCode::NOT_FOUND);
        visitor.get("/api/v1/capabilities").await.is_ok();
    }
}
