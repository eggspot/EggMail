use std::sync::Arc;

use eggmail_core::EmailAddress;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::mailboxes::delivery::{ArrivedEnvelope, ArrivedMail, LocalPlace};
use eggmail_server::mailboxes::mail_content::MailContent;
use eggmail_storage::records::{
    InboundActionKind, InboundAuthResults, InboundVerdict, MailFlags, MailFolderRole, Mailbox, MailboxPermission,
    MessageSource,
};
use serde_json::{Value, json};

use crate::api_mail::{ANNA, LAN, MailRig, has_reason, letter, letter_with};
use crate::api_rig::{Answer, texts_of};
use crate::mailbox_sending::header_of;
use crate::stores::{DAY, only};

impl MailRig {
    pub(crate) async fn arrives(&self, mailbox: &Mailbox, sender: &str, is_vouched: bool, text: &str) {
        let dmarc = if is_vouched { InboundVerdict::Pass } else { InboundVerdict::Fail };
        let mail = ArrivedMail {
            content: MailContent::read(text.to_owned().into()),
            received_at: self.now(),
            is_spam: false,
            verdict_json: None,
            envelope: ArrivedEnvelope {
                auth: InboundAuthResults { dmarc, ..InboundAuthResults::NOT_CHECKED },
                ..ArrivedEnvelope::unknown(sender.to_owned())
            },
        };
        let place = LocalPlace::Mailbox(Arc::new(mailbox.clone()));
        let delivered = self.server.api.deliveries.deliver(&mail, &[place]).await.expect("the delivery is answered");
        assert_eq!(delivered, Ok(1));
    }

    async fn lan_writes(&self, text: &str) {
        self.arrives(&self.mailbox, LAN, true, text).await;
    }

    async fn rule(&self, conditions: Value, actions: Value) {
        let rule = json!({ "name": "Rule", "rule": { "conditions": conditions, "actions": actions } });
        self.post("/rules", rule).await.is_created();
    }

    async fn put(&self, rest: &str, body: Value) -> Answer {
        self.anna.put(&self.path(rest), body).await
    }
}

fn subject_has(word: &str) -> Value {
    json!([{ "look": "subject", "test": "contains", "value": word }])
}

fn on_leave() -> Value {
    json!({ "isOn": true, "startsAt": null, "endsAt": null, "subject": "", "text": "I am away.", "onlyCompany": false })
}

on_both_stores! {
    async fn own_rules_sort_new_mail(store) {
        let rig = MailRig::new(store).await;
        let folder = rig.post("/folders", json!({ "name": "Invoices" })).await.is_created().id();
        let label = rig.post("/labels", json!({ "name": "Money" })).await.is_created();
        let actions = json!([{ "do": "move_to", "folderId": folder }, { "do": "label", "labelId": label.id() },
            { "do": "mark_read" }, { "do": "flag" }]);
        rig.rule(subject_has("invoice"), actions).await;
        rig.rule(subject_has("newsletter"), json!([{ "do": "delete" }])).await;
        rig.lan_writes(&letter("Your INVOICE", "pay")).await;
        rig.lan_writes(&letter("Newsletter", "news")).await;
        rig.lan_writes(&letter("Hello", "hi")).await;

        let sorted = rig.get(&format!("/messages?folderId={folder}")).await.is_ok();
        let invoice = &sorted.items()[0];
        assert_eq!((&invoice["subject"], &invoice["isSeen"]), (&json!("Your INVOICE"), &json!(true)));
        assert_eq!((&invoice["isFlagged"], &invoice["keywords"]), (&json!(true), &json!([label["keyword"]])));
        assert_eq!(only(rig.mail(MailFolderRole::Trash).await).subject.as_deref(), Some("Newsletter"));
        assert_eq!(only(rig.mail(MailFolderRole::Inbox).await).subject.as_deref(), Some("Hello"));
    }

    async fn blocked_people_go_to_spam_and_trusted_ones_never(store) {
        let rig = MailRig::new(store).await;
        let blocked = json!({ "sender": "customer.example", "isTrusted": false });
        rig.post("/senders", blocked).await.is_created();
        rig.lan_writes(&letter("one", "x")).await;
        assert_eq!(rig.mail(MailFolderRole::Spam).await.len(), 1);
        rig.post("/senders", json!({ "sender": LAN, "isTrusted": true })).await.is_created();
        rig.lan_writes(&letter("two", "x")).await;
        assert_eq!(only(rig.mail(MailFolderRole::Inbox).await).subject.as_deref(), Some("two"));
        let other = rig.open_mailbox(&rig.acme, "ben@example.com", &[]).await;
        rig.mail.ensure_mailbox(other.tenant_id, other.id, rig.now()).await.expect("the folders are created");
        rig.arrives(&other, "bob@customer.example", true, &letter("three", "x")).await;
        assert_eq!(rig.mail_in(&other, MailFolderRole::Inbox).await.len(), 1, "a list belongs to one mailbox");
    }

    async fn an_automatic_reply_goes_once_a_week_to_a_person(store) {
        let rig = MailRig::new(store).await;
        rig.put("/auto-reply", on_leave()).await.is_ok();
        rig.lan_writes(&letter("Question", "when?")).await;
        rig.lan_writes(&letter("Question again", "when?")).await;
        let reply = only(rig.claim_deliveries().await);
        assert_eq!(reply.recipient.as_str(), LAN);
        assert_eq!(reply.envelope_from, EmailAddress::null());
        assert_eq!(reply.source, MessageSource::System);
        let text = rig.queued_message(reply.message_id).await;
        assert_eq!(header_of(&text, "Auto-Submitted").as_deref(), Some("auto-replied"));
        assert_eq!(header_of(&text, "Subject").as_deref(), Some("Re: Question"));
        assert_eq!(header_of(&text, "In-Reply-To").as_deref(), Some("<Question@x>"));
        assert!(text.contains("I am away."));

        rig.pass(8 * DAY);
        rig.lan_writes(&letter("Question three", "when?")).await;
        let again: Vec<_> = rig.claim_deliveries().await;
        assert!(again.iter().any(|delivery| delivery.message_id != reply.message_id), "{again:?}");
    }

    async fn nobody_answers_a_machine_or_a_list(store) {
        let rig = MailRig::new(store).await;
        rig.put("/auto-reply", on_leave()).await.is_ok();
        for header in ["Auto-Submitted: auto-replied", "List-Id: <news.example>", "Precedence: bulk"] {
            let headers = format!("From: Lan <{LAN}>\r\nTo: {ANNA}\r\n{header}\r\n");
            rig.lan_writes(&letter_with(&headers, header, "x")).await;
        }
        rig.lan_writes(&letter_with(&format!("From: Lan <{LAN}>\r\nTo: team@other.example\r\n"), "Not me", "x")).await;
        rig.arrives(&rig.mailbox, "", true, &letter("Bounce", "x")).await;
        rig.arrives(&rig.mailbox, "no-reply@customer.example", true, &letter("Machine", "x")).await;
        assert!(rig.claim_deliveries().await.is_empty());
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 6);
    }

    async fn forwarding_follows_the_policy_of_the_company(store) {
        let rig = MailRig::new(store).await;
        let to = |address: &str| json!({ "addresses": [address], "keepsCopy": true });
        rig.put("/forwarding", to("archive@elsewhere.example")).await.is_ok();
        rig.lan_writes(&letter("one", "x")).await;
        let forwarded = only(rig.store.received(&rig.acme).await);
        assert_eq!((forwarded.action_kind, forwarded.envelope_to.as_str()), (InboundActionKind::Forward, ANNA));
        assert!(rig.server.inbound_action_wakes.count() > 0);
        assert_eq!(rig.mail(MailFolderRole::Inbox).await.len(), 1);

        let alice = rig.signed_in("alice").await;
        alice.patch("/api/v1/policy", json!({ "forwarding": "company" })).await.is_ok();
        rig.lan_writes(&letter("two", "x")).await;
        assert_eq!(rig.store.received(&rig.acme).await.len(), 1, "what was allowed before stops too");
        let refused = rig.put("/forwarding", to("archive@elsewhere.example")).await;
        has_reason(refused, ErrorCode::Forbidden, "forwarding_not_allowed");
        rig.put("/forwarding", to("ben@example.com")).await.is_ok();
        let member = rig.member("colleague", MailboxPermission::Send).await;
        let theirs = member.put(&rig.path("/forwarding"), to("ben@example.com")).await;
        has_reason(theirs, ErrorCode::Forbidden, "permission_missing");
    }

    async fn mail_from_outside_is_marked(store) {
        let rig = MailRig::new(store).await;
        rig.lan_writes(&letter("Outside", "x")).await;
        let ben = letter_with(&format!("From: ben@example.com\r\nTo: {ANNA}\r\n"), "Inside", "x");
        rig.arrives(&rig.mailbox, "ben@example.com", true, &ben).await;
        rig.arrives(&rig.mailbox, "ben@example.com", false, &ben.replace("Inside", "Pretended")).await;
        let messages = rig.get("/messages").await.is_ok();
        let of = |subject: &str| {
            let found = messages.items().iter().find(|message| message["subject"] == subject);
            found.expect("the message arrived")["isExternal"].clone()
        };
        assert_eq!((of("Outside"), of("Inside"), of("Pretended")), (json!(true), json!(false), json!(true)));
    }

    async fn a_read_receipt_is_sent_only_when_asked_and_once(store) {
        let rig = MailRig::new(store).await;
        let headers = format!("From: Lan <{LAN}>\r\nTo: {ANNA}\r\nDisposition-Notification-To: {LAN}\r\n");
        rig.lan_writes(&letter_with(&headers, "Read me", "x")).await;
        let message = only(rig.mail(MailFolderRole::Inbox).await);
        let shown = rig.anna.get(&rig.message_path(&message, "")).await.is_ok();
        assert_eq!(shown.string("receiptAskedBy"), LAN);
        assert!(rig.claim_deliveries().await.is_empty(), "reading alone tells nobody");
        let path = rig.message_path(&message, "/receipt");
        assert!(rig.anna.post(&path, json!({ "isSent": true })).await.status.is_success());
        let receipt = only(rig.claim_deliveries().await);
        let text = rig.queued_message(receipt.message_id).await;
        assert!(text.contains("disposition-notification"), "{text}");
        assert!(rig.anna.post(&path, json!({ "isSent": true })).await.status.is_client_error());
        let shown = rig.anna.get(&rig.message_path(&message, "")).await.is_ok();
        assert_eq!(shown["receiptAskedBy"], Value::Null);
    }

    async fn what_people_send_follows_the_rules_of_the_company(store) {
        let rig = MailRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let footer = json!({ "name": "Footer", "direction": "outgoing", "rule": {
            "conditions": [{ "look": "is_external", "value": true }],
            "actions": [{ "do": "add_text", "atTop": false, "text": "Acme Corp <Hanoi>" }],
        }});
        alice.post("/api/v1/mail-rules", footer).await.is_created();
        let secret = json!({ "name": "Secrets", "direction": "outgoing", "rule": {
            "conditions": subject_has("secret"), "actions": [{ "do": "refuse", "text": "Not by mail" }],
        }});
        alice.post("/api/v1/mail-rules", secret).await.is_created();
        let mail = |subject: &str| json!({ "to": [LAN], "subject": subject, "text": "Hi", "html": "<p>Hi</p>" });
        let refused = rig.post("/send", mail("A secret")).await;
        assert!(refused.status.is_client_error() && refused.text().contains("Not by mail"), "{refused:?}");
        assert!(rig.claim_deliveries().await.is_empty());
        rig.post("/send", mail("Offer")).await.is_accepted();
        let sent = rig.queued_message(only(rig.claim_deliveries().await).message_id).await;
        let read = MailContent::read(sent.clone().into());
        assert_eq!(read.subject.as_deref(), Some("Offer"));
        assert!(sent.contains("Acme Corp <Hanoi>") && sent.contains("Acme Corp &lt;Hanoi&gt;"), "{sent}");

        let key = rig.acme_key().await;
        key.sent(json!({ "to": [LAN], "subject": "A secret of a program" })).await;
        let of_program = rig.queued_message(only(rig.claim_deliveries().await).message_id).await;
        assert!(!of_program.contains("Hanoi"), "mail of a program is left alone");
    }

    async fn preferences_belong_to_the_person(store) {
        const PREFERENCES: &str = "/api/v1/mail/preferences";
        let rig = MailRig::new(store).await;
        let first = rig.anna.get(PREFERENCES).await.is_ok();
        assert_eq!((first.string("notifies"), &first["company"]["name"]), ("inbox", &json!("Acme Corp")));
        rig.anna.patch(PREFERENCES, json!({ "undoSeconds": 7 })).await.is_invalid(&["undoSeconds"]);
        rig.anna.patch(PREFERENCES, json!({ "weekStartsOn": "sunday", "readReceipts": "never" })).await.is_ok();
        let kept = rig.anna.get(PREFERENCES).await.is_ok();
        assert_eq!((kept.string("weekStartsOn"), kept.string("readReceipts")), ("sunday", "never"));
        let reader = rig.member("reader", MailboxPermission::Read).await;
        assert_eq!(reader.get(PREFERENCES).await.is_ok().string("weekStartsOn"), "monday");
    }
}

on_sqlite_store! {
    async fn unusable_rules_are_refused(store) {
        let rig = MailRig::new(store).await;
        let foreign = "0123456789abcdef0123456789abcdef";
        for (conditions, actions) in [
            (json!([]), json!([{ "do": "flag" }])),
            (subject_has("x"), json!([])),
            (subject_has(""), json!([{ "do": "flag" }])),
            (subject_has("x"), json!([{ "do": "move_to", "folderId": foreign }])),
            (subject_has("x"), json!([{ "do": "forward", "addresses": ["nobody"] }])),
        ] {
            let rule = json!({ "name": "Rule", "rule": { "conditions": conditions, "actions": actions } });
            rig.post("/rules", rule).await.is_problem(ErrorCode::ValidationFailed);
        }

        rig.rule(subject_has("x"), json!([{ "do": "flag" }])).await;
        let rules = rig.get("/rules").await.is_ok();
        assert_eq!(texts_of(rules.items(), "name"), ["Rule"]);
        let path = format!("/rules/{}", rules.items()[0]["id"].as_str().expect("an id"));
        rig.anna.delete(&rig.path(&path)).await.has_no_content();
        rig.lan_writes(&letter("x", "x")).await;
        assert!(!only(rig.mail(MailFolderRole::Inbox).await).flags.contains(MailFlags::FLAGGED));
    }
}
