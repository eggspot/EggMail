use eggmail_server::api::errors::ErrorCode;
use eggmail_testkit::{LocalhostTls, LoopbackHttp, http_response};
use http::StatusCode;
use serde_json::json;
use uuid::Uuid;

use crate::api_mail::{ANNA, LAN, MailRig, has_reason, letter_with};
use crate::api_rig::{ApiRig, texts_of, with_settings};
use crate::mailbox_sending::header_of;
use crate::stores::{TestStore, only};

const SITE: &str = "https://mail.example.com";

async fn public_rig(store: TestStore) -> ApiRig {
    ApiRig::with(store, with_settings(&[("Dashboard:PublicUrl", SITE)])).await
}

on_both_stores! {
    async fn a_recipient_leaves_with_one_click(store) {
        let rig = public_rig(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "one_click_unsubscribe": true })).await;
        let id: Uuid = id.trim_start_matches("msg_").parse().expect("an id");
        let raw = rig.queued_message(id).await;
        assert_eq!(header_of(&raw, "List-Unsubscribe-Post").as_deref(), Some("List-Unsubscribe=One-Click"));
        let link = header_of(&raw, "List-Unsubscribe").expect("a link");
        let link = link.trim_matches(['<', '>']);
        let path = link.strip_prefix(SITE).expect("a link to this server");

        let visitor = rig.anonymous();
        let page = visitor.get(path).await.is_ok();
        assert!(page.text().contains("Acme Corp") && page.text().contains("alex@gmail.test"), "{}", page.text());
        assert!(key.get("/api/v1/suppressions").await.is_ok().items().is_empty(), "looking changes nothing");
        visitor.post_nothing(path).await.is_ok();
        visitor.post_nothing(path).await.is_ok();
        let suppressed = key.get("/api/v1/suppressions").await.is_ok();
        assert_eq!(texts_of(suppressed.items(), "address"), ["alex@gmail.test"]);
        assert_eq!(texts_of(suppressed.items(), "reason"), ["unsubscribe"]);
        let other = rig.key_of(&rig.globex).await;
        assert!(other.get("/api/v1/suppressions").await.is_ok().items().is_empty());

        let mut forged = path.to_owned();
        let last = forged.pop().expect("a link");
        forged.push(if last == 'A' { 'B' } else { 'A' });
        visitor.post_nothing(&forged[..forged.len() - 4]).await.has_status(StatusCode::NOT_FOUND);
        visitor.get("/unsubscribe/nonsense").await.has_status(StatusCode::NOT_FOUND);
    }

    async fn people_still_write_to_somebody_who_left_a_list(store) {
        let rig = MailRig::new(store).await;
        let key = rig.acme_key().await;
        let unsubscribed = eggmail_storage::records::Suppression {
            tenant_id: rig.acme.id,
            address: LAN.to_owned(),
            reason: eggmail_storage::records::SuppressionReason::Unsubscribe,
            source: None,
            created_at: rig.now(),
            message_id: None,
        };
        rig.config.add_suppression(&unsubscribed).await.expect("the suppression is saved");
        rig.post("/send", json!({ "to": [LAN], "subject": "Hello", "text": "x" })).await.is_accepted();
        assert_eq!(rig.claim_deliveries().await.len(), 1);
        key.sent(json!({ "to": [LAN] })).await;
        assert!(rig.claim_deliveries().await.is_empty(), "mail of a program stays away");
    }
}

on_sqlite_store! {
    async fn the_link_belongs_to_one_recipient_and_needs_an_address(store) {
        let rig = public_rig(store).await;
        let key = rig.acme_key().await;
        let two = json!({ "to": ["alex@gmail.test", "sam@gmail.test"], "one_click_unsubscribe": true });
        key.send_message(two).await.is_problem(ErrorCode::ValidationFailed);
        assert!(rig.claim_deliveries().await.is_empty());
    }

    async fn without_a_public_address_there_is_no_link(store) {
        let rig = ApiRig::new(store).await;
        let answer = rig.acme_key().await.send_message(json!({ "one_click_unsubscribe": true })).await;
        answer.is_problem(ErrorCode::ValidationFailed);
    }

    async fn the_webmail_tells_the_sender_of_a_list(store) {
        let rig = MailRig::new(store).await;
        let service = LoopbackHttp::encrypted(LocalhostTls::shared(), http_response(200, "")).await;
        let list = |url: &str, one_click: bool| {
            let click = if one_click { "List-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n" } else { "" };
            format!("From: News <news@list.example>\r\nTo: {ANNA}\r\nList-Unsubscribe: <{url}>\r\n{click}")
        };
        let page_only = letter_with(&list("https://list.example/leave", false), "Page", "x");
        rig.arrives(&rig.mailbox, "news@list.example", true, &page_only).await;
        let message = only(rig.mail(eggmail_storage::records::MailFolderRole::Inbox).await);
        let shown = rig.anna.get(&rig.message_path(&message, "")).await.is_ok();
        assert_eq!(shown["unsubscribe"]["isOneClick"], json!(false));
        let refused = rig.anna.post_nothing(&rig.message_path(&message, "/unsubscribe")).await;
        has_reason(refused, ErrorCode::Conflict, "not_one_click");

        let inside = letter_with(&list(&service.url("/leave"), true), "Inside", "x");
        rig.arrives(&rig.mailbox, "news@list.example", true, &inside).await;
        let inbox = rig.mail(eggmail_storage::records::MailFolderRole::Inbox).await;
        let message = inbox.iter().find(|message| message.subject.as_deref() == Some("Inside")).expect("the message");
        let refused = rig.anna.post_nothing(&rig.message_path(message, "/unsubscribe")).await;
        has_reason(refused, ErrorCode::Conflict, "sender_did_not_answer");
        assert_eq!(service.call_count(), 0, "a link never reaches the own network");
    }
}
