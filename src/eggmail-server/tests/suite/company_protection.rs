use std::sync::atomic::Ordering;

use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{
    DashboardRole, InboundActionKind, MailFolderRole, MailMessage, Mailbox, MailboxPermission,
};
use serde_json::{Value, json};

use crate::api_mail::{OWN_MAILBOXES, has_reason};
use crate::api_rig::{Answer, ApiServer, ApiSetup, Client, texts_of};
use crate::fake_virus_scanner::{VIRUS, scanner_at, virus_scanner};
use crate::inbound_rig::{InboundRig, InboundSetup, Mail, SENDER, is_answered, mail, mail_from, mail_with};
use crate::intake_rig::send;
use crate::mailbox_sending::header_of;
use crate::stores::{TestStore, only};

const ANNA: &str = "anna@registered-only.example";
const BEN: &str = "ben@registered-only.example";
const CARL: &str = "carl@example.net";
const TEAM: &str = "team@registered-only.example";
const RULES: &str = "/api/v1/mail-rules";
const QUARANTINE: &str = "/api/v1/quarantine";
const GROUPS: &str = "/api/v1/groups";
const NOBODY: &str = "127.0.0.1:1";
const DANGEROUS: &str = "Content-Type: application/octet-stream; name=\"invoice.exe\"\r\n\
    Content-Disposition: attachment; filename=\"invoice.exe\"\r\n";

struct CompanyRig {
    inbound: InboundRig,
    api: ApiServer,
    anna: Mailbox,
    ben: Mailbox,
    alice: Client,
}

impl CompanyRig {
    async fn new(store: TestStore) -> Self {
        Self::with(store, InboundSetup::default()).await
    }

    async fn with(store: TestStore, setup: InboundSetup) -> Self {
        let inbound = InboundRig::start_with(store, setup).await;
        let store = &inbound.store;
        let anna = store.open_mailbox(&inbound.acme, ANNA, &[]).await;
        let ben = store.open_mailbox(&inbound.acme, BEN, &[]).await;
        store.add_user("alice", DashboardRole::Tenant, Some(&inbound.acme)).await;
        for (name, mailbox) in [("anna", &anna), ("ben", &ben)] {
            let user = store.add_user(name, DashboardRole::Member, Some(&inbound.acme)).await;
            store.permit(&user, mailbox, MailboxPermission::Manage).await;
        }
        let api = ApiServer::start(store, ApiSetup::default());
        let alice = store.signed_in_to(api.router(), "alice").await;
        inbound.publish_spf("sender.test", true);
        inbound.refresh().await;
        Self { inbound, api, anna, ben, alice }
    }

    async fn person(&self, name: &str) -> Client {
        self.inbound.store.signed_in_to(self.api.router(), name).await
    }

    async fn rule(&self, name: &str, direction: &str, rule: Value) -> Answer {
        let rule = json!({ "name": name, "direction": direction, "rule": rule });
        let made = self.alice.post(RULES, rule).await.is_created();
        self.inbound.refresh().await;
        made
    }

    async fn group(&self, members: Value) -> Answer {
        let mut group = json!({ "address": TEAM, "name": "Team" });
        for (name, value) in members.as_object().expect("members") {
            group[name] = value.clone();
        }

        let made = self.alice.post(GROUPS, group).await.is_created();
        self.inbound.refresh().await;
        made
    }

    async fn held(&self) -> Vec<Value> {
        self.alice.get(QUARANTINE).await.is_ok().items().to_vec()
    }

    async fn inbox_of(&self, mailbox: &Mailbox) -> Vec<MailMessage> {
        self.inbound.store.mail_in(mailbox, MailFolderRole::Inbox).await
    }

    async fn deliver(&self, message: &str) -> Reply {
        self.inbound.deliver(SENDER, ANNA, message).await
    }
}

fn on_every_message(actions: Value) -> Value {
    json!({ "actions": actions })
}

on_both_stores! {
    async fn a_dangerous_file_waits_until_an_administrator_decides(store) {
        let rig = CompanyRig::new(store).await;
        is_answered(&rig.deliver(&mail_with(DANGEROUS)).await, 250, "2.0.0");
        assert!(rig.inbox_of(&rig.anna).await.is_empty());
        let held = only(rig.held().await);
        assert_eq!((&held["reason"], &held["heldFor"]), (&json!("dangerous_file"), &json!("mailbox")));
        assert_eq!((&held["to"], &held["from"]), (&json!(ANNA), &json!(SENDER)));
        assert!(held["detail"].as_str().is_some_and(|detail| detail.contains("invoice.exe")), "{held}");

        let id = held["id"].as_str().expect("an id");
        let anna = rig.person("anna").await;
        let own = format!("{OWN_MAILBOXES}/{}/quarantine", ids::compact(rig.anna.id));
        assert_eq!(anna.get(&own).await.is_ok().items().len(), 1);
        let decided = anna.post_nothing(&format!("{own}/{id}/release")).await;
        has_reason(decided, ErrorCode::Forbidden, "administrator_decides");
        assert!(rig.alice.get(&format!("{QUARANTINE}/{id}/raw")).await.is_ok().text().contains("invoice.exe"));

        rig.alice.post_nothing(&format!("{QUARANTINE}/{id}/release")).await.has_no_content();
        let released = only(rig.inbox_of(&rig.anna).await);
        assert!(rig.inbound.store.mail_text(&released).await.contains("invoice.exe"));
        assert!(rig.held().await.is_empty());
        rig.alice.post_nothing(&format!("{QUARANTINE}/{id}/release")).await.is_problem(ErrorCode::NotFound);
    }

    async fn the_policy_refuses_or_delivers_dangerous_files(store) {
        let rig = CompanyRig::new(store).await;
        rig.alice.patch("/api/v1/policy", json!({ "dangerousFiles": "refuse" })).await.is_ok();
        rig.inbound.refresh().await;
        is_answered(&rig.deliver(&mail_with(DANGEROUS)).await, 550, "5.7.1");
        rig.alice.patch("/api/v1/policy", json!({ "dangerousFiles": "deliver" })).await.is_ok();
        rig.inbound.refresh().await;
        is_answered(&rig.deliver(&mail_with(DANGEROUS)).await, 250, "2.0.0");
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);
        assert!(rig.held().await.is_empty());
    }

    async fn rules_refuse_hold_mark_and_copy(store) {
        let rig = CompanyRig::new(store).await;
        let subject = |word: &str| json!([{ "look": "subject", "test": "contains", "value": word }]);
        let refuse = json!({ "conditions": subject("casino"), "actions": [{ "do": "refuse", "text": "No games" }] });
        rig.rule("No games", "incoming", refuse).await;
        let hold = json!({ "conditions": subject("contract"), "actions": [{ "do": "hold" }] });
        rig.rule("Contracts", "incoming", hold).await;
        let spam = json!({ "conditions": subject("offer"), "actions": [{ "do": "treat_as_spam" }] });
        rig.rule("Offers", "incoming", spam).await;
        let external = json!({
            "conditions": [{ "look": "is_external", "value": true }],
            "actions": [{ "do": "add_to_subject", "text": "[EXT]" }, { "do": "add_text", "atTop": true, "text": "Careful" },
                { "do": "copy_to", "addresses": [BEN] }],
        });
        rig.rule("Warning", "incoming", external).await;

        let with_subject = |subject| Mail { subject, ..Mail::default() }.text();
        let refused = rig.deliver(&with_subject("CASINO night")).await;
        is_answered(&refused, 550, "5.7.1");
        assert!(refused.to_string().contains("No games"), "{refused}");
        is_answered(&rig.deliver(&with_subject("The contract")).await, 250, "2.0.0");
        assert_eq!(only(rig.held().await)["reason"], json!("company_rule"));
        is_answered(&rig.deliver(&with_subject("Our offer")).await, 250, "2.0.0");
        assert_eq!(rig.inbound.store.mail_in(&rig.anna, MailFolderRole::Spam).await.len(), 1);
        is_answered(&rig.deliver(&with_subject("Hello")).await, 250, "2.0.0");

        let marked = only(rig.inbox_of(&rig.anna).await);
        assert_eq!(marked.subject.as_deref(), Some("[EXT] Hello"));
        assert!(rig.inbound.store.mail_text(&marked).await.contains("Careful"));
        assert!(!rig.inbox_of(&rig.ben).await.is_empty(), "the copy goes to Ben");
    }

    async fn a_person_releases_what_a_rule_held(store) {
        let rig = CompanyRig::new(store).await;
        rig.rule("Everything", "incoming", on_every_message(json!([{ "do": "hold" }]))).await;
        is_answered(&rig.deliver(&mail()).await, 250, "2.0.0");
        let id = only(rig.held().await)["id"].as_str().expect("an id").to_owned();
        let own = format!("{OWN_MAILBOXES}/{}/quarantine/{id}", ids::compact(rig.anna.id));
        rig.person("ben").await.post_nothing(&format!("{own}/release")).await.is_problem(ErrorCode::NotFound);
        rig.person("anna").await.post_nothing(&format!("{own}/release")).await.has_no_content();
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);

        is_answered(&rig.deliver(&mail()).await, 250, "2.0.0");
        rig.alice.patch("/api/v1/policy", json!({ "peopleReleaseMail": false })).await.is_ok();
        let id = only(rig.held().await)["id"].as_str().expect("an id").to_owned();
        let own = format!("{OWN_MAILBOXES}/{}/quarantine/{id}", ids::compact(rig.anna.id));
        let refused = rig.person("anna").await.delete(&own).await;
        has_reason(refused, ErrorCode::Forbidden, "administrator_decides");
        rig.alice.delete(&format!("{QUARANTINE}/{id}")).await.has_no_content();
        assert!(rig.held().await.is_empty());
    }

    async fn blocked_senders_and_their_subdomains_are_refused(store) {
        let rig = CompanyRig::new(store).await;
        let blocked = rig.alice.post("/api/v1/senders", json!({ "sender": "sender.test", "isTrusted": false })).await;
        let blocked = blocked.is_created().id();
        rig.inbound.refresh().await;
        is_answered(&rig.deliver(&mail()).await, 550, "5.7.1");
        let below = "bob@mail.sender.test";
        is_answered(&rig.inbound.deliver(below, ANNA, &mail_from(below)).await, 550, "5.7.1");
        rig.alice.delete(&format!("/api/v1/senders/{blocked}")).await.has_no_content();
        rig.inbound.refresh().await;
        is_answered(&rig.deliver(&mail()).await, 250, "2.0.0");

        rig.alice.post("/api/v1/senders", json!({ "sender": "not an address", "isTrusted": true })).await
            .is_invalid(&["sender"]);
        rig.person("ben").await.get("/api/v1/senders").await.is_problem(ErrorCode::Forbidden);
    }

    async fn a_group_reaches_its_members_inside_and_outside(store) {
        let rig = CompanyRig::new(store).await;
        let members = json!([{ "address": ANNA }, { "address": BEN }, { "address": "lan@customer.example" }]);
        let group = rig.group(json!({ "members": members })).await.id();
        is_answered(&rig.inbound.deliver(SENDER, TEAM, &mail()).await, 550, "5.7.1");
        assert!(rig.inbox_of(&rig.anna).await.is_empty(), "only people of the company may write");

        rig.alice.patch(&format!("{GROUPS}/{group}"), json!({ "whoMayWrite": "everyone" })).await.is_ok();
        rig.inbound.refresh().await;
        let wakes = rig.inbound.wakes.load(Ordering::Relaxed);
        is_answered(&rig.inbound.deliver(SENDER, TEAM, &mail()).await, 250, "2.0.0");
        for mailbox in [&rig.anna, &rig.ben] {
            let copy = only(rig.inbox_of(mailbox).await);
            let text = rig.inbound.store.mail_text(&copy).await;
            assert!(header_of(&text, "List-Id").is_some_and(|list| list.contains("team.registered-only.example")));
            assert_eq!(copy.from_address.as_deref(), Some(SENDER));
        }
        let forwarded = rig.inbound.store.everything_received(&rig.inbound.acme).await;
        let forwarded = only(forwarded);
        assert_eq!((forwarded.action_kind, forwarded.envelope_to.as_str()), (InboundActionKind::Forward, TEAM));
        assert!(rig.inbound.wakes.load(Ordering::Relaxed) >= wakes);

        let mut client = rig.inbound.connect().await;
        assert_eq!(send(&mut client, SENDER, &[TEAM, ANNA], &mail()).await.code(), 250);
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 2, "nobody gets one message twice");
    }

    async fn a_group_reaches_another_company_only_by_the_rules_of_that_company(store) {
        let rig = CompanyRig::new(store).await;
        let carl = rig.inbound.store.open_mailbox(&rig.inbound.globex, CARL, &[]).await;
        rig.inbound.store.add_user("gina", DashboardRole::Tenant, Some(&rig.inbound.globex)).await;
        let gina = rig.person("gina").await;
        let everybody = json!({ "address": "all@example.net", "name": "All", "members": [{ "address": CARL, "isModerator": true }],
            "whoMayWrite": "everyone", "isModerated": true });
        gina.post(GROUPS, everybody).await.is_created();
        let rule = on_every_message(json!([{ "do": "hold" }]));
        let rule = json!({ "name": "Look first", "direction": "incoming", "rule": rule });
        gina.post(RULES, rule).await.is_created();

        let members = json!([{ "address": ANNA }, { "address": CARL }, { "address": "all@example.net" }]);
        rig.group(json!({ "members": members, "whoMayWrite": "everyone" })).await;
        is_answered(&rig.inbound.deliver(SENDER, TEAM, &mail()).await, 250, "2.0.0");
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);
        assert!(rig.inbox_of(&carl).await.is_empty());
        let held = only(gina.get(QUARANTINE).await.is_ok().items().to_vec());
        assert_eq!((&held["reason"], &held["to"]), (&json!("company_rule"), &json!(CARL)));
        let forwarded = only(rig.inbound.store.everything_received(&rig.inbound.acme).await);
        assert_eq!(forwarded.action_kind, InboundActionKind::Forward, "their group is written to from outside");
    }

    async fn a_moderated_group_waits_for_its_moderator(store) {
        let rig = CompanyRig::new(store).await;
        let members = json!([{ "address": ANNA, "isModerator": true }, { "address": BEN }]);
        rig.group(json!({ "members": members, "whoMayWrite": "everyone", "isModerated": true })).await;
        is_answered(&rig.inbound.deliver(SENDER, TEAM, &mail()).await, 250, "2.0.0");
        assert!(rig.inbox_of(&rig.ben).await.is_empty());
        let moderation = "/api/v1/mail/moderation";
        assert!(rig.person("ben").await.get(moderation).await.is_ok().items().is_empty());
        let anna = rig.person("anna").await;
        let waiting = anna.get(moderation).await.is_ok();
        assert_eq!(texts_of(waiting.items(), "reason"), ["moderation"]);
        let id = waiting.items()[0]["id"].as_str().expect("an id");
        let refused = rig.person("ben").await.post_nothing(&format!("{moderation}/{id}/release")).await;
        refused.is_problem(ErrorCode::NotFound);
        anna.post_nothing(&format!("{moderation}/{id}/release")).await.has_no_content();
        assert_eq!((rig.inbox_of(&rig.anna).await.len(), rig.inbox_of(&rig.ben).await.len()), (1, 1));
    }

    async fn a_virus_is_held_and_nobody_but_an_administrator_releases_it(store) {
        let scanner = virus_scanner(&store, &[]).await;
        let rig = CompanyRig::with(store, InboundSetup { scanner: Some(scanner), ..InboundSetup::default() }).await;
        is_answered(&rig.deliver(&mail()).await, 250, "2.0.0");
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);
        let infected = Mail { body: VIRUS, ..Mail::default() }.text();
        is_answered(&rig.deliver(&infected).await, 250, "2.0.0");
        let held = only(rig.held().await);
        assert_eq!((&held["reason"], &held["detail"]), (&json!("virus"), &json!("Test.Virus")));
        let own = format!("{OWN_MAILBOXES}/{}/quarantine", ids::compact(rig.anna.id));
        let decided = rig.person("anna").await.delete(&format!("{own}/{}", held["id"].as_str().expect("an id"))).await;
        has_reason(decided, ErrorCode::Forbidden, "administrator_decides");
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);
    }
}

on_sqlite_store! {
    async fn an_infected_message_can_be_refused(store) {
        let scanner = virus_scanner(&store, &[("VirusScan:InfectedMail", "Refuse")]).await;
        let rig = CompanyRig::with(store, InboundSetup { scanner: Some(scanner), ..InboundSetup::default() }).await;
        let infected = Mail { body: VIRUS, ..Mail::default() }.text();
        is_answered(&rig.deliver(&infected).await, 550, "5.7.1");
        assert!(rig.held().await.is_empty());
    }

    async fn without_an_answer_of_the_scanner_the_sender_comes_back(store) {
        let scanner = scanner_at(&store, NOBODY, &[]);
        let rig = CompanyRig::with(store, InboundSetup { scanner: Some(scanner), ..InboundSetup::default() }).await;
        assert_eq!(rig.deliver(&mail()).await.code(), 451);
        assert!(rig.inbox_of(&rig.anna).await.is_empty());
    }

    async fn an_operator_can_deliver_mail_the_scanner_did_not_see(store) {
        let scanner = scanner_at(&store, NOBODY, &[("VirusScan:WhenUnavailable", "Deliver")]);
        let rig = CompanyRig::with(store, InboundSetup { scanner: Some(scanner), ..InboundSetup::default() }).await;
        assert_eq!(rig.deliver(&mail()).await.code(), 250);
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);
    }

    async fn unusable_rules_are_refused(store) {
        let rig = CompanyRig::new(store).await;
        let hold = on_every_message(json!([{ "do": "hold" }]));
        let outgoing = json!({ "name": "Out", "direction": "outgoing", "rule": hold });
        rig.alice.post(RULES, outgoing).await.is_invalid(&["rule"]);
        let nothing = json!({ "name": "", "direction": "sideways", "rule": on_every_message(json!([])) });
        rig.alice.post(RULES, nothing).await.is_invalid(&["name", "direction", "rule"]);
        let made = rig.rule("Fine", "incoming", hold).await;
        let path = format!("{RULES}/{}", made.id());
        let mut off = made.json.clone();
        for name in ["id", "changedAt"] {
            off.as_object_mut().expect("an object").remove(name);
        }
        off["enabled"] = json!(false);
        assert_eq!(rig.alice.put(&path, off).await.is_ok()["enabled"], json!(false));
        rig.inbound.refresh().await;
        is_answered(&rig.deliver(&mail()).await, 250, "2.0.0");
        assert_eq!(rig.inbox_of(&rig.anna).await.len(), 1);
        rig.alice.delete(&path).await.has_no_content();
        assert!(rig.alice.get(RULES).await.is_ok().items().is_empty());
    }
}
