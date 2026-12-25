use std::time::Duration;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::protection::quarantine::{HeldBecause, HeldFor, HeldNote};
use eggmail_storage::records::{
    DmarcReport, DomainStatus, InboundActionKind, InboundMessageDraft, MailFlags, MailFolderRole, MailboxStatus,
    WebhookAttempt, WebhookAttemptResult,
};
use http::{Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_inbound_messages::draft_for;
use crate::api_mail::letter;
use crate::api_mailboxes::MAILBOXES;
use crate::api_rig::{Answer, ApiRig, Client, message_with, one_with, text_of};
use crate::inbound_rig::{everything_stored, route};
use crate::route_index::{API, Route, documented_routes};
use crate::stores::{DAY, TestStore, only};

const MESSAGES: &str = "/api/v1/messages";
const WEBHOOKS: &str = "/api/v1/webhooks";
const HOOK: &str = "https://hooks.example.com/a-only";
const MAILBOX: &str = "a-private-mailbox@example.com";
const SUPPRESSED: &str = "a-private-suppressed@example.org";
const SUPPRESSED_IN_PATH: &str = "a-private-suppressed%40example.org";
const PRIVATE_TEXTS: [&str; 6] =
    ["a-private", "A's private", "a-recipient", "a-only", "example.com", "alice@sender.test"];

struct AcmeData {
    rig: ApiRig,
    alice: Client,
    domain: Uuid,
    message: Uuid,
    inbound_message: Uuid,
    inbound_route: Uuid,
    webhook: Uuid,
    webhook_event: Uuid,
    api_key: Uuid,
    smtp_credential: Uuid,
    mailbox: Uuid,
    member: Uuid,
    of_company: CompanyData,
}

struct CompanyData {
    person: Uuid,
    group: Uuid,
    rule: Uuid,
    sender: Uuid,
    hold: Uuid,
    held: Uuid,
    mail: Uuid,
    dmarc_report: Uuid,
}

impl CompanyData {
    async fn new(rig: &ApiRig, alice: &Client, domain: Uuid) -> Self {
        let made = async |path: &str, body: Value| alice.post(&format!("{API}{path}"), body).await.is_created().uuid();
        let person = made("/people", json!({ "userName": "a-private-person" })).await;
        let group = made("/groups", json!({ "address": "a-private-team@example.com", "name": "a-private-team" })).await;
        let rule = json!({ "actions": [{ "do": "treat_as_spam" }] });
        let rule =
            made("/mail-rules", json!({ "name": "a-private-rule", "direction": "incoming", "rule": rule })).await;
        let sender = made("/senders", json!({ "sender": "a-private.test", "isTrusted": false })).await;
        let hold = made("/holds", json!({ "name": "a-private-hold" })).await;

        let because = HeldBecause::virus("a-private-virus");
        let note = HeldNote { because, held_for: HeldFor::Mailbox, is_spam: false };
        let of_acme = rig.domain_of(&rig.acme).await;
        let received = draft_for(&of_acme, rig.now(), InboundActionKind::Quarantine);
        let received = InboundMessageDraft { note: Some(note.to_json()), ..received };
        let held = received.id;
        rig.inbound.accept(vec![received]).await.expect("the message is held");
        let mailbox = rig.mailbox_named(MAILBOX).await;
        let text = letter("a-private subject", "a-private text");
        let mail = rig.add_mail(&mailbox, MailFolderRole::Inbox, MailFlags::NONE, &text).await.id;
        let report = DmarcReport {
            id: ids::new_id(),
            tenant_id: rig.acme.id,
            domain_id: domain,
            reporter: "a-private-reporter".to_owned(),
            report_name: "a-private-report".to_owned(),
            begins_at: rig.now() - DAY,
            ends_at: rig.now(),
            policy_json: "{}".to_owned(),
            received_at: rig.now(),
        };
        assert!(rig.config.add_dmarc_report(&report, &[]).await.expect("the report is saved"));
        Self { person, group, rule, sender, hold, held, mail, dmarc_report: report.id }
    }

    fn ids(&self) -> [Uuid; 8] {
        [self.person, self.group, self.rule, self.sender, self.hold, self.held, self.mail, self.dmarc_report]
    }

    async fn is_untouched(&self, alice: &Client) {
        for (list, id) in [
            ("/people", self.person),
            ("/groups", self.group),
            ("/mail-rules", self.rule),
            ("/senders", self.sender),
            ("/holds", self.hold),
            ("/quarantine", self.held),
        ] {
            let answer = alice.get(&format!("{API}{list}")).await.is_ok();
            let thing = one_with(&answer["items"], "id", &ids::compact(id));
            assert_ne!(thing["enabled"], json!(false), "{list}");
            assert!(thing["releasedAt"].is_null(), "{list}");
        }
    }
}

impl AcmeData {
    async fn new(store: TestStore) -> Self {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let domain = rig.domain_of(&rig.acme).await;
        rig.receive_at(&domain, |_| {}).await;
        let inbound_route = rig.add_route(route(&rig.acme, &domain, everything_stored(10))).await;
        let received = draft_for(&domain, rig.now(), InboundActionKind::Store);
        let inbound_message = received.id;
        rig.inbound.accept(vec![received]).await.expect("the message is accepted");
        let sent = json!({
            "to": ["a-recipient@gmail.test"],
            "subject": "A's private subject",
            "text": "A's private body",
            "tags": ["a-private-tag"],
        });
        let message = alice.send_message(sent).await.is_accepted().uuid();
        let hook = json!({ "url": HOOK, "event_types": ["*"] });
        let webhook = alice.post(WEBHOOKS, hook).await.is_created().uuid();
        let key = json!({ "name": "a-private-key", "scopes": ["read"] });
        let api_key = alice.post("/api/v1/api-keys", key).await.is_created().uuid();
        let credential = json!({ "username": "a-private-user" });
        let smtp_credential = alice.post("/api/v1/smtp-credentials", credential).await.is_created().uuid();
        alice.post("/api/v1/suppressions", json!({ "address": SUPPRESSED })).await.is_created();
        let member = rig.user("alice").await.id;
        let members = json!([{ "userId": ids::compact(member), "permission": "manage" }]);
        let mailbox = json!({ "address": MAILBOX, "members": members });
        let mailbox = alice.post(MAILBOXES, mailbox).await.is_created().uuid();
        let webhook_event = failed_event(&rig, &alice, webhook).await;
        let of_company = CompanyData::new(&rig, &alice, domain.id).await;
        Self {
            rig,
            alice,
            domain: domain.id,
            message,
            inbound_message,
            inbound_route,
            webhook,
            webhook_event,
            api_key,
            smtp_credential,
            mailbox,
            member,
            of_company,
        }
    }

    async fn outsiders(&self) -> [(&'static str, Client); 3] {
        let rig = &self.rig;
        [
            ("a user", rig.signed_in("bob").await),
            ("a key", rig.key_of(&rig.globex).await),
            ("an administrator", rig.admin_of(&rig.globex).await),
        ]
    }

    fn path_of(&self, route: &Route) -> String {
        let id = [
            ("/domains/", self.domain),
            ("/inbound/messages/", self.inbound_message),
            ("/messages/", self.message),
            ("/webhook-events/", self.webhook_event),
            ("/webhooks/", self.webhook),
            ("/api-keys/", self.api_key),
            ("/smtp-credentials/", self.smtp_credential),
            ("/mailboxes/", self.mailbox),
            ("/people/", self.of_company.person),
            ("/groups/", self.of_company.group),
            ("/mail-rules/", self.of_company.rule),
            ("/senders/", self.of_company.sender),
            ("/holds/", self.of_company.hold),
            ("/quarantine/", self.of_company.held),
        ];
        let id = id.into_iter().find(|(part, _)| route.path.contains(part)).map(|(_, id)| ids::compact(id));
        let path = route.path.replace("{userId}", &ids::compact(self.member));
        let path = path.replace("{reportId}", &ids::compact(self.of_company.dmarc_report));
        let path = path.replace("{mailboxId}", &ids::compact(self.mailbox));
        let path = path.replace("{messageId}", &ids::compact(self.of_company.mail));
        let route = Route { path, ..route.clone() };
        path_with(&route, &id.unwrap_or_default(), &ids::compact(self.inbound_route), SUPPRESSED_IN_PATH)
    }

    fn secrets(&self) -> Vec<String> {
        let ids = [
            self.domain,
            self.message,
            self.inbound_message,
            self.inbound_route,
            self.webhook,
            self.webhook_event,
            self.api_key,
            self.smtp_credential,
            self.mailbox,
            self.member,
        ];
        let ids = ids.into_iter().chain(self.of_company.ids()).map(ids::compact);
        PRIVATE_TEXTS.iter().map(|text| (*text).to_owned()).chain(ids).collect()
    }

    async fn is_untouched(&self) {
        let Self { rig, alice, .. } = self;
        let acme = rig.acme.id;
        assert!(rig.config.domain(self.domain).await.expect("the domains are readable").is_some());
        let settings = rig.config.inbound_settings(self.domain).await.expect("the settings are readable");
        assert!(settings.is_some_and(|settings| settings.enabled));
        only(rig.config.inbound_routes(self.domain).await.expect("the routes are readable"));
        assert_eq!(rig.received(&rig.acme).await.len(), 2);

        let endpoint = only(rig.config.webhook_endpoints(Some(acme)).await.expect("the endpoints are readable"));
        assert_eq!((endpoint.url.as_str(), endpoint.enabled), (HOOK, true));
        let attempts = alice.get(&format!("{WEBHOOKS}/{}/attempts", ids::compact(self.webhook))).await.is_ok();
        assert_eq!(attempts.json.as_array().map(Vec::len), Some(1));
        assert!(rig.webhook_calls().await.is_empty());

        let keys = rig.config.api_keys(acme).await.expect("the keys are readable");
        assert!(keys.iter().any(|key| key.id == self.api_key && key.revoked_at.is_none()));
        let credentials = rig.config.smtp_credentials(acme).await.expect("the credentials are readable");
        assert!(credentials.iter().any(|credential| credential.user_name == "a-private-user"));
        assert!(rig.is_suppressed(&rig.acme, SUPPRESSED).await);
        let mailbox = rig.mailbox_named(MAILBOX).await;
        assert_eq!((mailbox.id, mailbox.status), (self.mailbox, MailboxStatus::Active));
        only(rig.config.mailbox_members(self.mailbox).await.expect("the members are readable"));
        assert_eq!(rig.status_of(&rig.acme, self.message).await, "queued");
        only(rig.claim_deliveries().await);
        self.of_company.is_untouched(alice).await;
    }
}

async fn failed_event(rig: &ApiRig, alice: &Client, webhook: Uuid) -> Uuid {
    let test = format!("{WEBHOOKS}/{}/test", ids::compact(webhook));
    let queued = alice.post_nothing(&test).await.is_accepted();
    let event: Uuid = queued.string("outboxId").parse().expect("an id");
    let calls = rig.webhook_calls().await;
    assert!(calls.iter().any(|call| call.id == event));
    for call in calls {
        let attempt = WebhookAttempt {
            outbox_id: call.id,
            at: rig.now(),
            status_code: Some(500),
            duration: Duration::from_millis(5),
            error_class: Some("http_500".to_owned()),
            response_snippet: None,
            event_type: None,
        };
        let recorded = rig.webhooks.complete(call.id, &attempt, WebhookAttemptResult::Failed).await;
        recorded.expect("the attempt is recorded");
    }

    event
}

fn path_with(route: &Route, id: &str, route_id: &str, address: &str) -> String {
    let path = route.path.replace("{id}", id).replace("{routeId}", route_id).replace("{outboxId}", id);
    let path = path.replace("{address}", address).replace("{index}", "0").replace("{userId}", id);
    let path = path.replace("{reportId}", id).replace("{mailboxId}", id).replace("{messageId}", id);
    if path.ends_with("/match") { format!("{path}?address=x%40example.com") } else { path }
}

fn path_of_nothing(route: &Route) -> String {
    let id = || ids::compact(ids::new_id());
    path_with(route, &id(), &id(), &format!("nobody-{}%40example.org", id()))
}

fn routes_to_one_thing() -> Vec<Route> {
    let is_of_tenant = |route: &Route| {
        let elsewhere = ["/admin/", "/mail/", "/gateway/", "/me/"];
        route.path.starts_with(API) && !elsewhere.iter().any(|part| route.path.contains(part))
    };
    let routes = documented_routes().into_iter().filter(|route| is_of_tenant(route) && route.path.contains('{'));
    routes.collect()
}

fn is_closed_for_operators(route: &Route) -> bool {
    route.path.contains("/compliance/") || route.path.ends_with("/quarantine/{id}/raw")
}

fn bodies_for(route: &Route) -> Vec<Value> {
    match (route.method(), route.path.as_str()) {
        (Method::PATCH, path) if path.contains("/webhooks/") => {
            vec![json!({ "enabled": false }), json!({ "url": "https://hooks.example.com/stolen" })]
        }
        (Method::PATCH, _) => vec![json!({ "enabled": false })],
        _ => vec![json!({})],
    }
}

async fn call(client: &Client, method: Method, path: &str, body: &Value) -> Answer {
    if matches!(method, Method::POST | Method::PATCH) {
        client.send_json(method, path, &body.to_string()).await
    } else {
        client.send(method, path, None, Bytes::new()).await
    }
}

on_both_stores! {
    async fn a_thing_of_another_tenant_is_answered_like_one_that_does_not_exist(store) {
        let data = AcmeData::new(store).await;
        let routes = routes_to_one_thing();
        assert!(routes.len() >= 45, "{}", routes.len());
        for (who, outsider) in data.outsiders().await {
            for route in &routes {
                for body in bodies_for(route) {
                    let foreign = call(&outsider, route.method(), &data.path_of(route), &body).await;
                    let missing = call(&outsider, route.method(), &path_of_nothing(route), &body).await;
                    let told = format!("{who}, {route:?}: {}", foreign.text());
                    let is_closed = who == "an administrator" && is_closed_for_operators(route);
                    let expected = if is_closed { StatusCode::FORBIDDEN } else { StatusCode::NOT_FOUND };
                    assert_eq!(foreign.status, expected, "{told}");
                    assert_eq!(foreign.status, missing.status, "{told}");
                    for member in ["code", "title", "detail", "status"] {
                        assert_eq!(foreign[member], missing[member], "{told}");
                    }

                    for secret in data.secrets() {
                        assert!(!foreign.text().contains(&secret), "{told} shows {secret}");
                    }
                }
            }
        }

        data.is_untouched().await;
    }

    async fn no_list_shows_anything_of_another_tenant(store) {
        let data = AcmeData::new(store).await;
        for (who, outsider) in data.outsiders().await {
            for path in [
                "/domains",
                "/messages?limit=200",
                "/messages?recipient=a-recipient%40gmail.test",
                "/messages?subject=private",
                "/messages?tag=a-private-tag",
                "/messages?sender=noreply%40example.com",
                "/messages?status=queued",
                "/inbound/messages?limit=200",
                "/inbound/usage",
                "/webhooks",
                "/api-keys",
                "/smtp-credentials",
                "/mailboxes",
                "/mailboxes?status=active",
                "/suppressions",
                "/stats",
                "/stats?domain=example.com",
                "/stats/recent-events",
                "/settings",
                "/people",
                "/groups",
                "/mail-rules",
                "/senders",
                "/quarantine",
                "/holds",
                "/audit",
                "/policy",
            ] {
                let answer = outsider.get(&format!("{API}{path}")).await.is_ok();
                for secret in data.secrets() {
                    assert!(!answer.text().contains(&secret), "{who}, {path} shows {secret}: {}", answer.text());
                }
            }
        }
    }

    async fn a_cursor_shows_nothing_of_the_tenant_it_comes_from(store) {
        let rig = ApiRig::new(store).await;
        let (acme, globex) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        for number in 0..3 {
            let to = format!("someone{number}@gmail.test");
            acme.sent(json!({ "to": [to], "subject": "A's private subject" })).await;
            globex.sent(json!({ "from": "me@globex.test", "to": [to], "subject": "B's private subject" })).await;
        }

        for (reader, owner, private) in
            [(&acme, &globex, ["B's private", "globex.test"]), (&globex, &acme, ["A's private", "example.com"])]
        {
            let first_page = owner.get(&format!("{MESSAGES}?limit=1")).await.is_ok();
            let cursor = text_of(&first_page["next_cursor"]);
            let answer = reader.get(&format!("{MESSAGES}?limit=200&cursor={cursor}")).await;
            assert!(matches!(answer.status, StatusCode::OK | StatusCode::BAD_REQUEST), "{}", answer.text());
            for text in private {
                assert!(!answer.text().contains(text), "{}", answer.text());
            }
        }
    }

    async fn nobody_sends_from_the_domain_of_another_tenant(store) {
        let rig = ApiRig::new(store).await;
        rig.add_domain(&rig.acme, "bücher.example", DomainStatus::Verified).await;
        let globex = rig.key_of(&rig.globex).await;
        for from in [
            "noreply@example.com",
            "NOREPLY@EXAMPLE.COM",
            "x@sub.example.com",
            "x@example.com.",
            "Acme <noreply@example.com>",
            "x@bücher.example",
            "x@xn--bcher-kva.example",
        ] {
            let answer = globex.post(MESSAGES, message_with(json!({ "from": from }))).await;
            let is_refused = matches!(answer.status, StatusCode::BAD_REQUEST | StatusCode::FORBIDDEN);
            assert!(is_refused, "{from}: {}", answer.text());
        }

        assert!(rig.claim_deliveries().await.is_empty());
    }

    async fn a_suppressed_address_is_suppressed_for_its_tenant_only(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        alice.post("/api/v1/suppressions", json!({ "address": SUPPRESSED })).await.is_created();
        let globex = rig.key_of(&rig.globex).await;
        globex.sent(json!({ "from": "me@globex.test", "to": [SUPPRESSED] })).await;
        assert_eq!(only(rig.claim_deliveries().await).recipient.to_string(), SUPPRESSED);
        let foreign = format!("/api/v1/suppressions/{SUPPRESSED_IN_PATH}");
        globex.delete(&foreign).await.is_problem(ErrorCode::NotFound);
        assert!(rig.is_suppressed(&rig.acme, SUPPRESSED).await);
    }
}
