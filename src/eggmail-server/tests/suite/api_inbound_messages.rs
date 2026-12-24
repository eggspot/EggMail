use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::{ids, timestamps};
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{
    BodyReference, Domain, InboundActionKind, InboundActionOutcome, InboundActionProgress, InboundAuthResults,
    InboundClaimLimits, InboundDmarcDisposition, InboundMessageDraft, InboundRoute, InboundVerdict,
};
use http::StatusCode;
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::api_inbound_settings::inbound_of;
use crate::api_rig::{Answer, ApiRig, Client, items_of, texts_of};
use crate::inbound_rig::{everything_stored, route};
use crate::stores::{HOUR, MINUTE, TestStore, only};

const MESSAGES: &str = "/api/v1/inbound/messages";
const USAGE: &str = "/api/v1/inbound/usage";
const NOTHING_MAY_RUN: &str = "default-src 'none'; sandbox";
const WORKER: &str = "worker";

struct Part<'a> {
    file_name: &'a str,
    content_type: &'a str,
    content: &'a str,
}

fn mime(subject: &str, text: &str, html: Option<&str>, attachments: &[Part<'_>]) -> String {
    let mut message = format!(
        "Received: from mail.sender.test (mail.sender.test [203.0.113.9]) by mx.egg.test; \
         Mon, 12 Oct 2026 12:30:00 +0000\r\n\
         Authentication-Results: mx.egg.test; spf=pass; dkim=pass; dmarc=pass\r\n\
         From: Alice <alice@sender.test>\r\n\
         To: support@example.com\r\n\
         Subject: {subject}\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n\
         --b1\r\nContent-Type: multipart/alternative; boundary=\"b2\"\r\n\r\n\
         --b2\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{text}\r\n"
    );
    if let Some(html) = html {
        message.push_str(&format!("--b2\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{html}\r\n"));
    }

    message.push_str("--b2--\r\n");
    for Part { file_name, content_type, content } in attachments {
        let content = STANDARD.encode(content);
        message.push_str(&format!(
            "--b1\r\nContent-Type: {content_type}; name=\"{file_name}\"\r\n\
             Content-Disposition: attachment; filename=\"{file_name}\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n{content}\r\n"
        ));
    }

    message.push_str("--b1--\r\n");
    message
}

struct MessageRig {
    api: ApiRig,
    example_com: Domain,
    globex_test: Domain,
    key: Client,
}

impl MessageRig {
    async fn new(store: TestStore) -> Self {
        let api = ApiRig::new(store).await;
        let example_com = api.domain_of(&api.acme).await;
        let globex_test = api.domain_of(&api.globex).await;
        let key = api.acme_key().await;
        Self { api, example_com, globex_test, key }
    }

    async fn receive(&self, kind: InboundActionKind) -> InboundMessageDraft {
        self.receive_with(&self.example_com, kind, |_| {}).await
    }

    async fn receive_with(
        &self,
        domain: &Domain,
        action_kind: InboundActionKind,
        change: impl FnOnce(&mut InboundMessageDraft),
    ) -> InboundMessageDraft {
        let mut draft = draft_for(domain, self.api.now(), action_kind);
        change(&mut draft);
        self.api.inbound.accept(vec![draft.clone()]).await.expect("the message is accepted");
        draft
    }

    async fn finish_action(&self, id: Uuid, outcome: InboundActionOutcome) {
        let limits = InboundClaimLimits::default();
        let claimed = self.api.inbound.claim_actions(WORKER, 5, self.api.now(), MINUTE, &limits).await;
        assert_eq!(only(claimed.expect("the actions are readable")).message.id, id);
        let is_kept = self.api.inbound.complete_action(id, WORKER, outcome).await;
        assert!(is_kept.expect("the outcome is recorded"));
    }

    async fn fail_action(&self, id: Uuid, error: &str) {
        let outcome = InboundActionOutcome::new(InboundActionProgress::Failed, self.api.now());
        self.finish_action(id, InboundActionOutcome { error: Some(error.to_owned()), ..outcome }).await;
    }

    async fn found(&self, query: &str) -> Vec<String> {
        ids_of(&self.key.get(&format!("{MESSAGES}?{query}")).await.is_ok())
    }

    async fn message_count(&self) -> i64 {
        let usage = self.api.inbound.usage(Some(self.api.acme.id), None).await;
        usage.expect("the usage is readable").messages
    }

    fn domain_path(&self) -> String {
        format!("/api/v1/domains/{}", ids::compact(self.example_com.id))
    }

    async fn has_domain(&self) -> bool {
        self.api.config.domain(self.example_com.id).await.expect("the domains are readable").is_some()
    }
}

pub(crate) fn draft_for(
    domain: &Domain,
    received_at: OffsetDateTime,
    action_kind: InboundActionKind,
) -> InboundMessageDraft {
    let sender_domain = Some("sender.test".to_owned());
    InboundMessageDraft {
        id: ids::new_id_at(received_at),
        tenant_id: domain.tenant_id,
        domain_id: domain.id,
        domain: domain.name.clone(),
        received_at,
        remote_address: "203.0.113.9".to_owned(),
        helo: Some("mail.sender.test".to_owned()),
        tls_used: true,
        envelope_from: "alice@sender.test".to_owned(),
        envelope_to: format!("support@{}", domain.name),
        subject: Some("Hello".to_owned()),
        auth: InboundAuthResults {
            spf: InboundVerdict::Pass,
            spf_domain: sender_domain.clone(),
            dkim: InboundVerdict::Pass,
            dkim_domain: sender_domain,
            dmarc: InboundVerdict::Fail,
            dmarc_policy: Some("reject".to_owned()),
            ..InboundAuthResults::NOT_CHECKED
        },
        disposition: InboundDmarcDisposition::None,
        route_id: Some(ids::new_id()),
        action_kind,
        note: None,
        raw: mime("Hello", "plain body", None, &[]).into(),
    }
}

fn path_of(draft: &InboundMessageDraft) -> String {
    format!("{MESSAGES}/{}", ids::compact(draft.id))
}

fn ids_of(answer: &Answer) -> Vec<String> {
    texts_of(answer.items(), "id").into_iter().map(str::to_owned).collect()
}

fn compact_ids<'a>(drafts: impl IntoIterator<Item = &'a InboundMessageDraft>) -> Vec<String> {
    drafts.into_iter().map(|draft| ids::compact(draft.id)).collect()
}

on_both_stores! {
    async fn a_message_is_listed_with_its_verdicts_and_without_its_content(store) {
        let rig = MessageRig::new(store).await;
        let raw = mime("Quarterly report", "see attached", None, &[]);
        let size = raw.len();
        let draft = rig.receive_with(&rig.example_com, InboundActionKind::Store, |draft| {
            draft.raw = raw.into();
            draft.subject = Some("Quarterly report".to_owned());
            draft.disposition = InboundDmarcDisposition::Flagged;
        });
        let draft = draft.await;
        let list = rig.key.get(MESSAGES).await.is_ok();
        let expected = json!({
            "id": ids::compact(draft.id),
            "domainId": ids::compact(rig.example_com.id),
            "domain": "example.com",
            "receivedAt": "2026-10-12T12:30:00.000Z",
            "remoteIp": "203.0.113.9",
            "helo": "mail.sender.test",
            "tls": true,
            "from": "alice@sender.test",
            "to": "support@example.com",
            "subject": "Quarterly report",
            "size": size,
            "auth": {
                "spf": { "result": "pass", "domain": "sender.test" },
                "spfHelo": { "result": "none" },
                "dkim": { "result": "pass", "domain": "sender.test" },
                "dmarc": { "result": "fail", "policy": "reject" },
                "arc": { "result": "none" },
            },
            "dmarcFlagged": true,
            "routeId": draft.route_id.map(ids::compact),
            "action": {
                "kind": "store",
                "state": "done",
                "attempts": 0,
                "retryGeneration": 0,
                "nextAttemptAt": null,
                "finishedAt": list["items"][0]["action"]["finishedAt"],
                "lastError": null,
                "forwardMessageId": null,
            },
            "hasRaw": true,
        });
        assert_eq!(list.json, json!({ "items": [expected], "next_cursor": null }));
    }

    async fn a_message_is_shown_with_its_headers_bodies_and_attachments(store) {
        let rig = MessageRig::new(store).await;
        let attachments = [
            Part { file_name: "report.txt", content_type: "text/plain", content: "numbers" },
            Part { file_name: "chart.png", content_type: "image/png", content: "PNG" },
        ];
        let raw = mime("Report", "Dear team,\r\nsee attached.", Some("<p>Dear team</p>"), &attachments);
        let draft = rig.receive_with(&rig.example_com, InboundActionKind::Store, |draft| draft.raw = raw.into());
        let shown = rig.key.get(&path_of(&draft.await)).await.is_ok();
        let content = &shown["content"];
        assert_eq!(content["state"], "available");
        assert_eq!(content["text"], "Dear team,\r\nsee attached.");
        assert_eq!(content["html"], "<p>Dear team</p>");
        assert_eq!(content["truncated"], false);
        let names = texts_of(items_of(&content["headers"]), "name");
        let expected =
            ["Received", "Authentication-Results", "From", "To", "Subject", "MIME-Version", "Content-Type"];
        assert_eq!(names, expected);
        assert_eq!(content["headers"][4], json!({ "name": "Subject", "value": "Report" }));
        let attachment = |index: usize, name: &str, content_type: &str, size: usize| json!({
            "index": index,
            "filename": name,
            "content_type": content_type,
            "size": size,
            "content_id": null,
            "disposition": "attachment",
        });
        let expected = [attachment(0, "report.txt", "text/plain", 7), attachment(1, "chart.png", "image/png", 3)];
        assert_eq!(items_of(&content["attachments"]), expected);
    }

    async fn the_message_and_its_attachments_are_downloads_that_a_browser_never_shows(store) {
        let rig = MessageRig::new(store).await;
        let script = "<script>alert(1)</script>";
        let page = Part { file_name: "../../etc/pa ss;wd.html", content_type: "text/html", content: script };
        let raw = mime("Files", "see attachments", None, &[page]);
        let draft = rig.receive_with(&rig.example_com, InboundActionKind::Store, |draft| {
            draft.raw = raw.clone().into();
        });
        let draft = draft.await;
        let path = path_of(&draft);
        let whole = rig.key.get(&format!("{path}/raw")).await.is_ok();
        assert_eq!(whole.text(), raw);
        assert_eq!(whole.header("Content-Type"), Some("message/rfc822"));
        let named = format!("attachment; filename=\"{}.eml\"", ids::compact(draft.id));
        assert_eq!(whole.header("Content-Disposition"), Some(named.as_str()));

        let part = rig.key.get(&format!("{path}/attachments/0")).await.is_ok();
        assert_eq!(part.text(), script);
        assert_eq!(part.header("Content-Type"), Some("application/octet-stream"));
        assert_eq!(part.header("X-Original-Content-Type"), Some("text/html"));
        assert_eq!(part.header("Content-Disposition"), Some("attachment; filename=\"pa ss_wd.html\""));
        for download in [&whole, &part] {
            assert_eq!(download.header("X-Content-Type-Options"), Some("nosniff"));
            assert_eq!(download.header("Content-Security-Policy"), Some(NOTHING_MAY_RUN));
            assert_eq!(download.header("Cache-Control"), Some("no-store"));
        }

        for index in ["1", "x", "-1", "+0"] {
            rig.key.get(&format!("{path}/attachments/{index}")).await.is_problem(ErrorCode::NotFound);
        }
    }

    async fn a_discarded_message_has_no_content_to_show_or_download(store) {
        let rig = MessageRig::new(store).await;
        let path = path_of(&rig.receive(InboundActionKind::Discard).await);
        for download in ["raw", "attachments/0"] {
            rig.key.get(&format!("{path}/{download}")).await.is_problem(ErrorCode::InboundBodyGone);
        }

        let shown = rig.key.get(&path).await.is_ok();
        assert_eq!(shown["hasRaw"], false);
        assert_eq!(shown["content"]["state"], "no_body");
        assert_eq!(shown["content"]["headers"], json!([]));
    }

    async fn the_client_tries_again_when_the_object_storage_does_not_answer(store) {
        let rig = MessageRig::new(store).await;
        let draft = rig.receive(InboundActionKind::Store).await;
        let reference = BodyReference::Inbound { message_id: draft.id };
        assert!(rig.api.bodies.complete_move(reference, "inbound/1").await.expect("the move is answered"));
        let path = path_of(&draft);
        rig.key.get(&path).await.is_problem(ErrorCode::NotReady);
        let answer = rig.key.get(&format!("{path}/raw")).await.is_problem(ErrorCode::NotReady);
        assert!(answer.header("Retry-After").is_some());
    }

    async fn messages_are_filtered_and_paged_newest_first(store) {
        let rig = MessageRig::new(store).await;
        let mut drafts = Vec::new();
        for index in 0..5 {
            rig.api.pass(MINUTE);
            let kind = if index % 2 == 0 { InboundActionKind::Webhook } else { InboundActionKind::Store };
            let draft = rig.receive_with(&rig.example_com, kind, |draft| {
                draft.envelope_to = if index < 3 { "sales@example.com" } else { "info@example.com" }.to_owned();
                draft.envelope_from = if index == 4 { "bob@other.test" } else { "alice@sender.test" }.to_owned();
                draft.subject = Some(format!("Invoice {index}"));
            });
            drafts.push(draft.await);
        }

        rig.receive_with(&rig.globex_test, InboundActionKind::Store, |_| {}).await;
        let newest_first = |indexes: &[usize]| compact_ids(indexes.iter().map(|index| &drafts[*index]));
        let at = |index: usize| timestamps::iso_milliseconds(drafts[index].received_at);
        let filters: [(String, &[usize]); 13] = [
            (String::new(), &[4, 3, 2, 1, 0]),
            ("recipient=Sales@Example.com".to_owned(), &[2, 1, 0]),
            ("sender=bob@other.test".to_owned(), &[4]),
            ("subject=voice%203".to_owned(), &[3]),
            ("action=webhook".to_owned(), &[4, 2, 0]),
            ("state=pending".to_owned(), &[4, 2, 0]),
            ("dmarc=fail".to_owned(), &[4, 3, 2, 1, 0]),
            ("dmarcFlagged=true".to_owned(), &[]),
            (format!("route={}", ids::compact(drafts[1].route_id.expect("a route"))), &[1]),
            (format!("domainId={}", ids::compact(rig.example_com.id)), &[4, 3, 2, 1, 0]),
            (format!("domainId={}", ids::compact(rig.globex_test.id)), &[]),
            (format!("from={}&to={}", at(1), at(3)), &[2, 1]),
            ("cursor=garbage".to_owned(), &[]),
        ];
        for (filter, expected) in filters {
            assert_eq!(rig.found(&filter).await, newest_first(expected), "{filter}");
        }

        let (mut found, mut cursor) = (Vec::new(), String::new());
        loop {
            let page = rig.key.get(&format!("{MESSAGES}?limit=2{cursor}")).await.is_ok();
            found.extend(ids_of(&page));
            match page["next_cursor"].as_str() {
                Some(next) => cursor = format!("&cursor={next}"),
                None => break,
            }
        }

        assert_eq!(found, newest_first(&[4, 3, 2, 1, 0]));
    }

    async fn an_invalid_filter_is_refused_with_its_name(store) {
        let rig = MessageRig::new(store).await;
        let invalid = [
            ("limit", "0"),
            ("limit", "500"),
            ("domainId", "zzz"),
            ("route", "zzz"),
            ("action", "teleport"),
            ("state", "stuck"),
            ("dmarc", "maybe"),
            ("dmarcFlagged", "perhaps"),
            ("from", "yesterday"),
        ];
        for (name, value) in invalid {
            rig.key.get(&format!("{MESSAGES}?{name}={value}")).await.is_invalid(&[name]);
        }
    }

    async fn the_messages_of_another_tenant_are_unknown(store) {
        let rig = MessageRig::new(store).await;
        let theirs = rig.receive_with(&rig.globex_test, InboundActionKind::Webhook, |_| {}).await;
        assert!(rig.found("").await.is_empty());
        let other_key = rig.api.key_of(&rig.api.globex).await;
        assert_eq!(ids_of(&other_key.get(MESSAGES).await.is_ok()), compact_ids([&theirs]));

        let path = path_of(&theirs);
        for answer in [
            rig.key.get(&path).await,
            rig.key.get(&format!("{path}/raw")).await,
            rig.key.get(&format!("{path}/attachments/0")).await,
            rig.key.delete(&path).await,
            rig.key.post_nothing(&format!("{path}/retry")).await,
            rig.key.get(&format!("{MESSAGES}/not-an-id")).await,
        ] {
            answer.is_problem(ErrorCode::NotFound);
        }

        other_key.get(&path).await.is_ok();
    }

    async fn deleting_a_message_deletes_its_body(store) {
        let rig = MessageRig::new(store).await;
        let draft = rig.receive(InboundActionKind::Store).await;
        let path = path_of(&draft);
        rig.key.delete(&path).await.has_no_content();
        rig.key.get(&path).await.is_problem(ErrorCode::NotFound);
        rig.key.delete(&path).await.is_problem(ErrorCode::NotFound);
        let raw = rig.api.inbound.raw(draft.tenant_id, draft.id).await.expect("the bodies are readable");
        assert!(raw.is_none());
    }

    async fn a_failed_action_is_repeated_on_request(store) {
        let rig = MessageRig::new(store).await;
        let draft = rig.receive(InboundActionKind::Webhook).await;
        let path = path_of(&draft);
        let retry = format!("{path}/retry");
        let pending = rig.key.post_nothing(&retry).await.is_problem(ErrorCode::Conflict);
        assert_eq!(pending["reason"], "already_pending");

        rig.fail_action(draft.id, "HTTP 500").await;
        let failed = rig.key.get(&path).await.is_ok();
        assert_eq!(failed["action"]["state"], "failed");
        assert_eq!(failed["action"]["lastError"], "HTTP 500");
        assert_eq!(failed["action"]["attempts"], 1);
        assert_eq!(failed["action"]["retryGeneration"], 0);

        rig.api.pass(HOUR);
        assert_eq!(rig.api.server.inbound_action_wakes.count(), 0);
        let retried = rig.key.post_nothing(&retry).await.is_accepted();
        assert_eq!(retried.uuid(), draft.id);
        assert_eq!(retried["action"]["state"], "pending");
        assert_eq!(retried["action"]["attempts"], 0);
        assert_eq!(retried["action"]["retryGeneration"], 1);
        assert_eq!(rig.api.server.inbound_action_wakes.count(), 1);
        rig.fail_action(draft.id, "HTTP 500").await;

        let stored = path_of(&rig.receive(InboundActionKind::Store).await);
        let refused = rig.key.post_nothing(&format!("{stored}/retry")).await.is_problem(ErrorCode::Conflict);
        assert_eq!(refused["reason"], "not_retryable");
    }

    async fn the_usage_counts_the_messages_of_the_tenant(store) {
        let rig = MessageRig::new(store).await;
        let nothing = json!({
            "messages": 0, "bodyBytes": 0, "pending": 0, "failed": 0, "oldestPendingAt": null,
        });
        assert_eq!(rig.key.get(USAGE).await.is_ok().json, nothing);
        let waiting = rig.receive_with(&rig.example_com, InboundActionKind::Webhook, |draft| {
            draft.received_at -= 2 * HOUR;
            draft.id = ids::new_id_at(draft.received_at);
        });
        let waiting = waiting.await;
        let stored = rig.receive(InboundActionKind::Store).await;
        rig.receive_with(&rig.globex_test, InboundActionKind::Store, |_| {}).await;
        let usage = json!({
            "messages": 2,
            "bodyBytes": waiting.raw.len() + stored.raw.len(),
            "pending": 1,
            "failed": 0,
            "oldestPendingAt": "2026-10-12T10:30:00.000Z",
        });
        let of_domain = format!("{USAGE}?domainId={}", ids::compact(rig.example_com.id));
        for path in [USAGE, &of_domain] {
            assert_eq!(rig.key.get(path).await.is_ok().json, usage, "{path}");
        }

        rig.key.get(&format!("{USAGE}?domainId=zzz")).await.is_invalid(&["domainId"]);
    }

    async fn an_administrator_reads_the_mail_of_the_named_tenant(store) {
        let rig = MessageRig::new(store).await;
        rig.receive_with(&rig.globex_test, InboundActionKind::Store, |_| {}).await;
        let admin = rig.api.signed_in("root").await;
        admin.get(MESSAGES).await.is_problem(ErrorCode::ValidationFailed);
        for (tenant, count) in [(&rig.api.globex, 1), (&rig.api.acme, 0)] {
            let messages = admin.clone().acting_for(tenant.id).get(MESSAGES).await.is_ok();
            assert_eq!(messages.items().len(), count, "{}", tenant.name);
        }
    }

    async fn reading_and_changing_need_their_own_scopes(store) {
        let rig = MessageRig::new(store).await;
        let reader = rig.api.key_with(&rig.api.acme, &[Scope::InboundRead]).await;
        let writer = rig.api.key_with(&rig.api.acme, &[Scope::InboundWrite]).await;
        let path = path_of(&rig.receive(InboundActionKind::Webhook).await);
        let inbound = inbound_of(&rig.example_com);
        let everything = json!({ "match": { "kind": "catch_all" }, "action": { "kind": "store" } });
        let raw = format!("{path}/raw");
        for read in [&inbound, &path, &raw] {
            reader.get(read).await.is_ok();
        }

        for answer in [
            reader.patch(&inbound, json!({ "retentionDays": 3 })).await,
            reader.post(&format!("{inbound}/routes"), everything.clone()).await,
            reader.delete(&path).await,
            reader.post_nothing(&format!("{path}/retry")).await,
            reader.delete(&format!("{MESSAGES}?sender=a@b.test")).await,
            writer.get(&inbound).await,
            writer.get(&path).await,
            writer.get(&raw).await,
            writer.get(MESSAGES).await,
        ] {
            answer.is_problem(ErrorCode::Forbidden);
        }

        writer.patch(&inbound, json!({ "retentionDays": 3 })).await.is_ok();
        writer.post(&format!("{inbound}/routes"), everything).await.is_created();
        writer.delete(&path).await.has_no_content();
    }

    async fn an_erasure_needs_a_filter_and_stays_within_the_tenant(store) {
        let rig = MessageRig::new(store).await;
        let from_victim = |draft: &mut InboundMessageDraft| draft.envelope_from = "victim@sender.test".to_owned();
        for _ in 0..3 {
            rig.receive_with(&rig.example_com, InboundActionKind::Store, from_victim).await;
        }

        let kept = rig.receive(InboundActionKind::Store).await;
        let theirs = rig.receive_with(&rig.globex_test, InboundActionKind::Store, from_victim).await;
        for without_filter in ["", "?limit=5"] {
            rig.key.delete(&format!("{MESSAGES}{without_filter}")).await.is_invalid(&["filter"]);
        }

        rig.key.delete(&format!("{MESSAGES}?dmarc=maybe")).await.is_invalid(&["dmarc"]);
        assert_eq!(rig.message_count().await, 4);
        for deleted in [3, 0] {
            let erased = rig.key.delete(&format!("{MESSAGES}?sender=Victim@Sender.test")).await.is_ok();
            assert_eq!(erased.json, json!({ "deleted": deleted }));
        }

        assert_eq!(rig.found("").await, compact_ids([&kept]));
        let raw = rig.api.inbound.raw(theirs.tenant_id, theirs.id).await.expect("the bodies are readable");
        assert!(raw.is_some());
    }

    async fn a_domain_with_received_mail_is_deleted_only_together_with_the_mail(store) {
        let rig = MessageRig::new(store).await;
        rig.receive(InboundActionKind::Store).await;
        rig.receive(InboundActionKind::Webhook).await;
        let domain = rig.domain_path();
        let refused = rig.key.delete(&domain).await.is_problem(ErrorCode::Conflict);
        assert_eq!(refused["reason"], "inbound_messages_exist");
        assert_eq!(refused["messages"], 2);
        assert!(rig.has_domain().await);

        let purge = format!("{domain}?purgeInbound=true");
        let only_domains = rig.api.key_with(&rig.api.acme, &[Scope::Domains]).await;
        only_domains.delete(&purge).await.is_problem(ErrorCode::Forbidden);
        assert_eq!(rig.message_count().await, 2);

        rig.api.receive_at(&rig.example_com, |_| {}).await;
        rig.key.delete(&purge).await.has_no_content();
        assert!(!rig.has_domain().await);
        assert_eq!(rig.message_count().await, 0);
    }

    async fn only_a_key_that_may_read_the_mail_is_told_how_much_there_is(store) {
        let rig = MessageRig::new(store).await;
        rig.receive(InboundActionKind::Store).await;
        let cases: [(&[Scope], Option<Value>); 2] =
            [(&[Scope::Domains], None), (&[Scope::Domains, Scope::InboundRead], Some(json!(1)))];
        for (scopes, count) in cases {
            let key = rig.api.key_with(&rig.api.acme, scopes).await;
            let refused = key.delete(&rig.domain_path()).await.has_status(StatusCode::CONFLICT);
            assert_eq!(refused["reason"], "inbound_messages_exist");
            assert_eq!(refused.json.get("messages"), count.as_ref());
        }
    }

    async fn the_detail_names_what_the_route_does_now_and_the_note_of_a_finished_action(store) {
        let rig = MessageRig::new(store).await;
        let endpoint = rig.api.add_webhook_for(&rig.api.acme, &["inbound.action.failed"]).await;
        let now_stored = route(&rig.api.acme, &rig.example_com, everything_stored(1));
        let first_webhook = InboundRoute {
            action_kind: InboundActionKind::Webhook,
            webhook_endpoint_id: Some(endpoint.id),
            ..now_stored.clone()
        };
        rig.api.add_route(first_webhook).await;
        let draft = rig.receive_with(&rig.example_com, InboundActionKind::Webhook, |draft| {
            draft.route_id = Some(now_stored.id);
        });
        let draft = draft.await;
        let before = rig.key.get(&path_of(&draft)).await.is_ok();
        assert_eq!(before["action"]["kind"], "webhook");
        assert_eq!(before["action"]["currentKind"], "webhook");

        rig.api.add_route(now_stored).await;
        let done = InboundActionOutcome::new(InboundActionProgress::Done, rig.api.now());
        let note = Some("route_is_now_store".to_owned());
        rig.finish_action(draft.id, InboundActionOutcome { note, ..done }).await;
        let after = rig.key.get(&path_of(&draft)).await.is_ok();
        assert_eq!(after["action"]["kind"], "webhook");
        assert_eq!(after["action"]["currentKind"], "store");
        assert_eq!(after["action"]["state"], "done");
        assert_eq!(after["action"]["note"], "route_is_now_store");

        let list = rig.key.get(MESSAGES).await.is_ok();
        let listed = &list["items"][0]["action"];
        assert_eq!(listed["note"], "route_is_now_store");
        assert!(listed.get("currentKind").is_none());
    }
}
