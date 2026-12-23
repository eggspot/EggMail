use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::BoxFuture;
use eggmail_server::mailboxes::received_verdict::{ReceivedVerdict, SpamReason};
use eggmail_server::spam_filter::{Lesson, ScannedMail, SpamAction, SpamFilter, SpamVerdict};
use eggmail_storage::records::{InboundDmarcAction, MailFolderRole, Mailbox};
use eggmail_testkit::{LoopbackHttp, ManualClock, ReceivedCall, RecordedLog, http_response};
use serde_json::json;

use crate::fake_cloudflare::http_client;
use crate::inbound_rig::{CLIENT, HOST, InboundRig, InboundSetup, SENDER, SUPPORT, is_answered, mail};
use crate::runtime_rig::World;
use crate::settings_rig::valid;
use crate::stores::{START, TestStore, lines_of, only};

const ANNA: &str = "anna@registered-only.example";
const PASSWORD: &str = "controller-password";
const MESSAGE: Bytes = Bytes::from_static(b"Subject: Hello\r\n\r\nHi there.\r\n");

fn verdict(action: &str) -> String {
    let answer = json!({
        "action": action,
        "score": 7.5,
        "required_score": 15.0,
        "symbols": { "BAYES_SPAM": { "score": 5.1 } },
    });
    http_response(200, &answer.to_string())
}

fn filter_with(more: &[(&str, &str)], log: &Arc<RecordedLog>) -> SpamFilter {
    let clock = Arc::new(ManualClock::starting_at(START));
    let filter = SpamFilter::of_settings(&valid(more).spam_filter, HOST, http_client(), clock, Arc::clone(log) as _);
    filter.expect("the settings are usable").expect("the spam filter is configured")
}

fn filter_at(rspamd: &LoopbackHttp) -> Arc<SpamFilter> {
    Arc::new(filter_with(&[("SpamFilter:Rspamd:Url", &*rspamd.url(""))], &Arc::default()))
}

async fn check(filter: &SpamFilter) -> Option<SpamVerdict> {
    let mail = ScannedMail {
        client: IpAddr::from([203, 0, 113, 9]),
        helo: "mail.sender.test",
        sender: SENDER,
        recipients: &[ANNA, SUPPORT],
        message: &MESSAGE,
    };
    filter.check(mail).await
}

fn values_of<'a>(call: &'a ReceivedCall, name: &str) -> Vec<&'a str> {
    let fields = call.headers.iter().filter(|(known, _)| known.eq_ignore_ascii_case(name));
    fields.map(|(_, value)| value.as_str()).collect()
}

struct Rig {
    inbound: InboundRig,
    anna: Mailbox,
}

impl Rig {
    async fn asking(store: TestStore, rspamd: &LoopbackHttp) -> Self {
        let setup = InboundSetup { spam_filter: Some(filter_at(rspamd)), ..InboundSetup::default() };
        let inbound = InboundRig::start_with(store, setup).await;
        let anna = inbound.store.open_mailbox(&inbound.acme, ANNA, &[]).await;
        inbound.refresh().await;
        Self { inbound, anna }
    }

    async fn verdicts_in(&self, folder: MailFolderRole) -> Vec<ReceivedVerdict> {
        let messages = self.inbound.store.mail_in(&self.anna, folder).await;
        messages.iter().map(|message| ReceivedVerdict::of_json(message.verdict_json.as_deref())).collect()
    }
}

#[tokio::test]
async fn the_filter_is_told_who_sent_the_message_to_whom() {
    let rspamd = LoopbackHttp::answering(verdict("no action")).await;
    let settings =
        [("SpamFilter:Rspamd:Url", &*rspamd.url("/filter/")), ("SpamFilter:Rspamd:Password", PASSWORD)];
    let checked = check(&filter_with(&settings, &Arc::default())).await;
    let expected = SpamVerdict { action: SpamAction::Deliver, score: 7.5, required_score: 15.0 };
    assert_eq!(checked, Some(expected));

    let call = only(rspamd.calls());
    assert!(call.request_line.starts_with("POST /filter/checkv2 "), "{}", call.request_line);
    assert_eq!(call.body, MESSAGE);
    let expected: [(&str, &[&str]); 6] = [
        ("IP", &["203.0.113.9"]),
        ("Helo", &["mail.sender.test"]),
        ("From", &[SENDER]),
        ("Rcpt", &[ANNA, SUPPORT]),
        ("Hostname", &[HOST]),
        ("Password", &[PASSWORD]),
    ];
    for (name, values) in expected {
        assert_eq!(values_of(&call, name), values, "{name}");
    }
}

#[tokio::test]
async fn every_action_of_the_filter_has_a_meaning() {
    for (action, expected) in [
        ("no action", SpamAction::Deliver),
        ("greylist", SpamAction::Deliver),
        ("an action of a later version", SpamAction::Deliver),
        ("add header", SpamAction::PutIntoSpam),
        ("rewrite subject", SpamAction::PutIntoSpam),
        ("quarantine", SpamAction::PutIntoSpam),
        ("soft reject", SpamAction::TryLater),
        ("reject", SpamAction::Refuse),
    ] {
        let rspamd = LoopbackHttp::answering(verdict(action)).await;
        let checked = check(&filter_at(&rspamd)).await;
        assert_eq!(checked.map(|verdict| verdict.action), Some(expected), "{action}");
    }
}

#[tokio::test]
async fn an_unusable_answer_is_no_verdict() {
    let too_long = format!("{{\"action\":\"reject\",\"x\":\"{}\"}}", "x".repeat(2 * 1024 * 1024));
    for response in [
        http_response(500, "{\"action\":\"reject\"}"),
        http_response(403, "{\"error\":\"Unauthorized\"}"),
        http_response(200, "<html></html>"),
        http_response(200, "{\"score\":1}"),
        http_response(200, &too_long),
    ] {
        let rspamd = LoopbackHttp::answering(response).await;
        assert_eq!(check(&filter_at(&rspamd)).await, None);
    }
}

#[tokio::test]
async fn a_filter_that_does_not_answer_in_time_is_not_waited_for() {
    let rspamd = LoopbackHttp::answering_later(|_: &ReceivedCall| -> BoxFuture<'static, String> {
        Box::pin(std::future::pending())
    })
    .await;
    let log = Arc::default();
    let settings =
        [("SpamFilter:Rspamd:Url", &*rspamd.url("")), ("SpamFilter:Rspamd:Timeout", "00:00:00.050")];
    let filter = filter_with(&settings, &log);
    let checked = tokio::time::timeout(Duration::from_secs(20), check(&filter)).await;
    assert_eq!(checked.expect("the check ends"), None);
    assert!(only(lines_of(&log)).contains("the spam filter gave no verdict"));
}

#[tokio::test]
async fn messages_are_taught_as_spam_or_ham() {
    let rspamd = LoopbackHttp::answering(http_response(200, "{\"success\":true}")).await;
    let url = rspamd.url("");
    let without_lessons = filter_at(&rspamd);
    without_lessons.learn(Lesson::Spam, MESSAGE).await;
    assert!(!without_lessons.learns() && rspamd.call_count() == 0);

    let settings = [
        ("SpamFilter:Rspamd:Url", &*url),
        ("SpamFilter:Rspamd:LearnUrl", &*url),
        ("SpamFilter:Rspamd:Password", PASSWORD),
    ];
    let filter = filter_with(&settings, &Arc::default());
    assert!(filter.learns());
    filter.learn(Lesson::Spam, MESSAGE).await;
    filter.learn(Lesson::Ham, MESSAGE).await;
    let calls = rspamd.calls();
    let paths: Vec<_> = calls.iter().filter_map(|call| call.request_line.split(' ').nth(1)).collect();
    assert_eq!(paths, ["/learnspam", "/learnham"]);
    assert!(calls.iter().all(|call| call.body == MESSAGE && call.header("password") == Some(PASSWORD)));
}

on_both_stores! {
    async fn the_filter_decides_where_mail_for_a_mailbox_goes(store) {
        let rspamd = LoopbackHttp::answering(verdict("add header")).await;
        let rig = Rig::asking(store, &rspamd).await;
        assert_eq!(rig.inbound.deliver(SENDER, ANNA, &mail()).await.code(), 250);
        let verdict = only(rig.verdicts_in(MailFolderRole::Spam).await);
        assert_eq!(verdict.spam_reason, Some(SpamReason::Filter));
        assert_eq!((verdict.spam_score, verdict.spam_required_score), (Some(7.5), Some(15.0)));
        let call = only(rspamd.calls());
        assert_eq!((values_of(&call, "ip"), values_of(&call, "rcpt")), (vec![CLIENT], vec![ANNA]));
        assert!(String::from_utf8_lossy(&call.body).contains("Subject: Hello\r\n"));
    }

    async fn clean_mail_goes_to_the_inbox_with_its_score(store) {
        let rspamd = LoopbackHttp::answering(verdict("no action")).await;
        let rig = Rig::asking(store, &rspamd).await;
        assert_eq!(rig.inbound.deliver(SENDER, ANNA, &mail()).await.code(), 250);
        let verdict = only(rig.verdicts_in(MailFolderRole::Inbox).await);
        assert_eq!((verdict.spam_reason, verdict.spam_score), (None, Some(7.5)));
    }

    async fn the_filter_can_refuse_mail_or_ask_for_it_later(store) {
        let rspamd = LoopbackHttp::answering_with(|call| {
            let is_worst = String::from_utf8_lossy(&call.body).contains("worst");
            Some(verdict(if is_worst { "reject" } else { "soft reject" }))
        })
        .await;
        let rig = Rig::asking(store, &rspamd).await;
        for (text, code, enhanced_code) in [("worst", 550, "5.7.1"), ("new", 451, "4.7.1")] {
            let message = mail().replace("Hi there.", text);
            is_answered(&rig.inbound.deliver(SENDER, ANNA, &message).await, code, enhanced_code);
        }

        for folder in [MailFolderRole::Inbox, MailFolderRole::Spam] {
            assert!(rig.verdicts_in(folder).await.is_empty(), "{folder:?}");
        }
    }

    async fn mail_is_delivered_when_the_filter_is_away(store) {
        let rspamd = LoopbackHttp::answering(http_response(503, "")).await;
        let rig = Rig::asking(store, &rspamd).await;
        assert_eq!(rig.inbound.deliver(SENDER, ANNA, &mail()).await.code(), 250);
        let verdict = only(rig.verdicts_in(MailFolderRole::Inbox).await);
        assert_eq!((verdict.spam_reason, verdict.spam_score), (None, None));
    }

    async fn a_refusal_by_dmarc_comes_before_the_filter(store) {
        let rspamd = LoopbackHttp::answering(verdict("soft reject")).await;
        let rig = Rig::asking(store, &rspamd).await;
        rig.inbound.store.open_mailbox(&rig.inbound.acme, SUPPORT, &[]).await;
        rig.inbound.publish_spf("sender.test", false);
        rig.inbound.publish_dmarc("sender.test", "reject");
        rig.inbound.act_on_dmarc(&rig.inbound.example_org, InboundDmarcAction::Reject).await;
        is_answered(&rig.inbound.deliver(SENDER, SUPPORT, &mail()).await, 550, "5.7.1");
    }

    async fn mail_for_routes_is_not_shown_to_the_filter(store) {
        let rspamd = LoopbackHttp::answering(verdict("reject")).await;
        let rig = Rig::asking(store, &rspamd).await;
        assert_eq!(rig.inbound.deliver_to_support(&mail()).await.code(), 250);
        assert_eq!(rspamd.call_count(), 0);
        rig.inbound.received_by_acme().await;
    }

    async fn the_running_server_asks_the_configured_filter(store) {
        let rspamd = LoopbackHttp::answering(verdict("add header")).await;
        let url = rspamd.url("");
        let world = World::receiving(store).await.with_settings(&[("SpamFilter:Rspamd:Url", &*url)]);
        let anna = world.open_mailbox(&world.acme, "anna@example.org", &[]).await;
        let rig = world.start().await;
        assert_eq!(rig.receive(SENDER, "anna@example.org", &mail()).await.code(), 250);
        assert_eq!(rig.mail_in(&anna, MailFolderRole::Spam).await.len(), 1);
        assert_eq!(rspamd.call_count(), 1);
        rig.stop().await;
    }
}
