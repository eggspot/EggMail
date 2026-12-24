use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{MailFolderRole, MailboxPermission, WebhookOutboxItem};
use eggmail_storage::stores::webhooks::PLATFORM_ENDPOINT_ID;
use serde_json::{Value, json};

use crate::agent_rig::Agent;
use crate::api_mail::{HELLO, LAN, MailRig, has_reason, letter};
use crate::api_rig::{Answer, text_of};
use crate::mailbox_sending::header_of;
use crate::stores::{MINUTE, only};

struct Waiting {
    id: String,
    draft_id: String,
}

impl Waiting {
    fn body(&self) -> Value {
        json!({ "draftId": self.draft_id })
    }
}

impl MailRig {
    async fn asking_agent(&self) -> Agent {
        self.agent(json!({ "sending": "with_approval", "recipients": "anyone" })).await
    }

    async fn waiting(&self) -> Waiting {
        let approval = only(self.approvals().await);
        let text = |name: &str| text_of(&approval[name]).to_owned();
        Waiting { id: text("id"), draft_id: text("draftId") }
    }

    async fn asked_for(&self, agent: &Agent, members: Value) -> Waiting {
        let mut message = json!({ "to": [LAN], "subject": "Offer", "text": "Two boxes" });
        message.as_object_mut().expect("an object").extend(members.as_object().cloned().unwrap_or_default());
        let answer = agent.call("send_message", message).await.is_done();
        assert_eq!(answer["status"], "waiting_for_approval");
        let waiting = self.waiting().await;
        assert_eq!(answer["draft_id"], waiting.draft_id);
        waiting
    }

    async fn approve(&self, waiting: &Waiting) -> Answer {
        self.post(&format!("/approvals/{}/send", waiting.id), waiting.body()).await
    }

    async fn discard(&self, waiting: &Waiting) -> Answer {
        self.post(&format!("/approvals/{}/discard", waiting.id), json!({})).await
    }

    pub(crate) async fn platform_events_queued(&self) -> Vec<WebhookOutboxItem> {
        let items = self.webhooks.claim("test", 100, self.now(), MINUTE).await.expect("the outbox is readable");
        items.into_iter().filter(|item| item.endpoint_id == PLATFORM_ENDPOINT_ID).collect()
    }
}

on_both_stores! {
    async fn a_message_is_sent_as_the_owner_saw_it(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let file = json!({ "file_name": "prices.csv", "content_type": "text/csv", "content_base64": "YTsx" });
        let members = json!({
            "to": [format!("Lan Anh <{LAN}>")],
            "bcc": ["boss@customer.example"],
            "html": "<p>Hai hộp</p>",
            "attachments": [file],
        });
        let waiting = rig.asked_for(&agent, members).await;
        rig.nothing_was_sent().await;
        let approval = only(rig.approvals().await);
        assert_eq!(approval["connection"], json!({ "id": agent.id, "name": "Assistant" }));
        let draft = &approval["draft"];
        assert_eq!((&draft["id"], &draft["subject"]), (&json!(waiting.draft_id), &json!("Offer")));
        assert_eq!(approval["requestedAt"], "2026-10-12T12:30:00.000Z");

        let answer = rig.approve(&waiting).await.is_accepted();
        let sent = only(rig.sent_mail().await);
        assert_eq!((answer.id(), answer.string("status")), (ids::compact(sent.id), "queued"));
        let copy = rig.mail_text(&sent).await;
        assert!(copy.contains("prices.csv") && copy.contains("YTsx"), "{copy}");
        assert!(!copy.contains("X-EggMail-Draft"), "{copy}");
        assert_eq!(header_of(&copy, "Bcc").as_deref(), Some("boss@customer.example"));
        assert!(rig.mail(MailFolderRole::Drafts).await.is_empty() && rig.approvals().await.is_empty());
        assert_eq!(rig.claim_deliveries().await.len(), 2);
        has_reason(rig.approve(&waiting).await, ErrorCode::Conflict, "already_decided");
        has_reason(rig.discard(&waiting).await, ErrorCode::Conflict, "already_decided");
        assert_eq!(rig.sent_mail().await.len(), 1);
    }

    async fn an_approved_answer_stays_in_its_conversation(store) {
        let rig = MailRig::with_agents(store).await;
        let received = rig.received(&letter("Order", "Two boxes please")).await;
        let agent = rig.asking_agent().await;
        let reply = json!({ "message_id": ids::compact(received.id), "text": "Yes" });
        assert_eq!(agent.call("reply", reply).await.is_done()["status"], "waiting_for_approval");
        rig.approve(&rig.waiting().await).await.is_accepted();
        let sent = only(rig.sent_mail().await);
        assert_eq!(sent.thread_id, received.thread_id);
        assert_eq!(header_of(&rig.mail_text(&sent).await, "In-Reply-To").as_deref(), Some("<Order@x>"));
        let answered = rig.get(&format!("/messages/{}", ids::compact(received.id))).await.is_ok();
        assert_eq!(answered["isAnswered"], true);
    }

    async fn a_discarded_message_is_gone(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let waiting = rig.asked_for(&agent, json!({ "idempotency_key": "offer-1" })).await;
        rig.discard(&waiting).await.has_no_content();
        assert!(rig.mail(MailFolderRole::Drafts).await.is_empty() && rig.approvals().await.is_empty());
        has_reason(rig.approve(&waiting).await, ErrorCode::Conflict, "already_decided");
        let again = json!({ "to": [LAN], "subject": "Offer", "text": "Two boxes", "idempotency_key": "offer-1" });
        assert_eq!(agent.call("send_message", again).await.is_done()["status"], "declined");
        assert!(rig.approvals().await.is_empty());
        rig.nothing_was_sent().await;
    }

    async fn a_message_changed_meanwhile_is_not_sent_unseen(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let waiting = rig.asked_for(&agent, json!({})).await;
        let other = Waiting { id: waiting.id.clone(), draft_id: ids::compact(ids::new_id()) };
        has_reason(rig.approve(&other).await, ErrorCode::Conflict, "draft_changed");
        let path = rig.path(&format!("/drafts/{}", waiting.draft_id));
        let edited = rig.anna.put(&path, json!({ "to": [LAN], "text": "Three boxes" })).await.is_ok().id();
        has_reason(rig.approve(&waiting).await, ErrorCode::Conflict, "draft_changed");
        rig.nothing_was_sent().await;
        let changed = rig.waiting().await;
        assert_eq!((&changed.id, &changed.draft_id), (&waiting.id, &edited));
        rig.approve(&changed).await.is_accepted();
        assert!(rig.mail_text(&only(rig.sent_mail().await)).await.contains("Three boxes"));
    }

    async fn a_deleted_draft_waits_no_longer(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let waiting = rig.asked_for(&agent, json!({})).await;
        rig.post("/messages/delete", json!({ "messageIds": [waiting.draft_id] })).await.is_ok();
        assert!(rig.approvals().await.is_empty());
        assert!(rig.approve(&waiting).await.status.is_client_error());
        rig.nothing_was_sent().await;
    }

    async fn a_message_that_cannot_be_sent_keeps_waiting(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let waiting = rig.asked_for(&agent, json!({})).await;
        rig.change_mailbox(&rig.mailbox, |mailbox| mailbox.daily_send_limit = Some(0)).await;
        has_reason(rig.approve(&waiting).await, ErrorCode::Forbidden, "sending_not_allowed");
        assert_eq!(rig.waiting().await.id, waiting.id);
        rig.change_mailbox(&rig.mailbox, |_| ()).await;
        rig.approve(&waiting).await.is_accepted();
        assert_eq!(rig.sent_mail().await.len(), 1);
    }

    async fn two_people_deciding_at_once_send_one_message(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let waiting = rig.asked_for(&agent, json!({})).await;
        let answers = tokio::join!(rig.approve(&waiting), rig.approve(&waiting), rig.approve(&waiting));
        let accepted = [answers.0, answers.1, answers.2].iter().filter(|answer| answer.status.is_success()).count();
        assert_eq!((accepted, rig.sent_mail().await.len()), (1, 1));
        assert_eq!(rig.claim_deliveries().await.len(), 1);
    }

    async fn whoever_may_send_from_the_mailbox_decides(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let waiting = rig.asked_for(&agent, json!({ "to": [HELLO, LAN] })).await;
        let send = rig.path(&format!("/approvals/{}/send", waiting.id));
        let reader = rig.member("reader", MailboxPermission::Read).await;
        assert_eq!(reader.get(&rig.path("/approvals")).await.is_ok().items().len(), 1);
        has_reason(reader.post(&send, waiting.body()).await, ErrorCode::Forbidden, "permission_missing");
        rig.end(&agent).await;
        assert_eq!(only(rig.approvals().await)["connection"]["name"], "Assistant");
        let writer = rig.member("writer", MailboxPermission::Send).await;
        writer.post(&send, waiting.body()).await.is_accepted();
        assert_eq!(rig.sent_mail().await.len(), 1);
        let unknown = Waiting { id: ids::compact(ids::new_id()), draft_id: waiting.draft_id };
        rig.approve(&unknown).await.is_problem(ErrorCode::NotFound);
    }

    async fn the_platform_hears_that_a_message_waits(store) {
        let rig = MailRig::with_agents(store).await;
        let agent = rig.asking_agent().await;
        let waiting = rig.asked_for(&agent, json!({ "idempotency_key": "offer-1" })).await;
        let again = json!({ "to": [LAN], "subject": "Offer", "text": "Two boxes", "idempotency_key": "offer-1" });
        agent.call("send_message", again).await.is_done();
        let event = only(rig.platform_events_queued().await);
        assert_eq!(event.event_type, "mailbox.approval.requested");
        let payload: Value = serde_json::from_str(&event.payload_json).expect("the payload is JSON");
        let data = &payload["data"];
        assert_eq!((&data["approval_id"], &data["draft_id"]), (&json!(waiting.id), &json!(waiting.draft_id)));
        assert_eq!((&data["connection_name"], &data["subject"]), (&json!("Assistant"), &json!("Offer")));
        assert_eq!(data["mailbox_id"], ids::compact(rig.mailbox.id));
    }
}
