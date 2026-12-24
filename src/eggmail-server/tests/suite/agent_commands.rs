use std::sync::atomic::{AtomicUsize, Ordering};

use eggmail_server::commands::Exit;
use eggmail_server::settings::layers::{BootstrapFile, SettingInputs};
use eggmail_testkit::{LoopbackHttp, ReceivedCall, http_response};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::commands::{Answer, run};
use crate::settings_rig::environment;
use crate::stores::only;

const KEY: &str = "egmk_AAAAAAAA_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

struct MailServer(LoopbackHttp);

impl MailServer {
    async fn answering(result: Value) -> Self {
        Self::answering_with(move |_| tool_result(&result, false)).await
    }

    async fn answering_with(result: impl Fn(usize) -> Value + Send + Sync + 'static) -> Self {
        let call = AtomicUsize::new(0);
        let answer = move |_: &ReceivedCall| {
            let number = call.fetch_add(1, Ordering::SeqCst);
            let answer = json!({ "jsonrpc": "2.0", "id": 1, "result": result(number) });
            Some(http_response(200, &answer.to_string()))
        };
        Self(LoopbackHttp::answering_with(answer).await)
    }

    async fn run(&self, arguments: &[&str]) -> Answer {
        let server = self.0.url("");
        run_with(arguments, &[("EGGMAIL_SERVER", server.as_str()), ("EGGMAIL_AGENT_KEY", KEY)]).await
    }

    fn question(&self) -> (String, Value) {
        let call = only(self.0.calls());
        assert!(call.request_line.starts_with("POST /mcp "), "{}", call.request_line);
        assert_eq!(call.header("authorization"), Some(format!("Bearer {KEY}").as_str()));
        let question: Value = serde_json::from_slice(&call.body).expect("the question is JSON");
        assert_eq!(question["method"], "tools/call");
        let name = question["params"]["name"].as_str().expect("the tool has a name").to_owned();
        (name, question["params"]["arguments"].clone())
    }
}

fn tool_result(value: &Value, is_error: bool) -> Value {
    let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    json!({ "content": [{ "type": "text", "text": text }], "isError": is_error })
}

async fn run_with(arguments: &[&str], variables: &[(&str, &str)]) -> Answer {
    let arguments = arguments.iter().map(|argument| (*argument).to_owned()).collect();
    let environment = environment(variables);
    run(SettingInputs { arguments, environment, bootstrap_file: BootstrapFile::Ignored, ..SettingInputs::default() })
        .await
}

fn a_message() -> Value {
    json!({
        "message_id": "m1",
        "thread_id": "t1",
        "folder": "Inbox",
        "received_at": "2026-10-12T12:30:00Z",
        "from": "Lan <lan@customer.example>",
        "to": ["anna@example.com", "ben@example.com"],
        "subject": "Order\n\u{1b}[2J7",
        "text": "Two boxes\n\u{1b}]0;gone\u{7}please\n\n",
        "attachments": [{ "file_name": "a.pdf", "section": "2", "size": 1200 }],
    })
}

#[tokio::test]
async fn mailboxes_and_messages_are_listed_for_people_and_for_programs() {
    let mailboxes = json!({
        "mailboxes": [{ "address": "anna@example.com", "unread": 3, "may_send": "with_approval" }],
    });
    let server = MailServer::answering(mailboxes.clone()).await;
    let answer = server.run(&["mail", "mailboxes"]).await;
    assert_eq!(answer.output, "anna@example.com  unread: 3  sending: with_approval\n");
    assert_eq!(server.question(), ("list_mailboxes".to_owned(), json!({})));
    let as_json = MailServer::answering(mailboxes.clone()).await.run(&["mail", "mailboxes", "--json"]).await;
    let printed: Value = serde_json::from_str(&as_json.output).expect("the output is JSON");
    assert_eq!((as_json.exit, printed), (Exit::Success, mailboxes));

    let mut found = a_message();
    found["is_unread"] = json!(true);
    let server = MailServer::answering(json!({ "messages": [found], "next_cursor": "c2" })).await;
    let options = ["--mailbox", "anna@example.com", "--query", "from:lan box", "--limit=5", "--cursor", "c1"];
    let answer = server.run(&[&["mail", "list"][..], &options].concat()).await;
    let expected = "* 2026-10-12T12:30:00Z  Lan <lan@customer.example>  Order [2J7\n    \
                    thread t1  message m1\nThere is more: --cursor c2\n";
    assert_eq!((answer.exit, answer.output.as_str()), (Exit::Success, expected));
    let asked = json!({ "mailbox": "anna@example.com", "query": "from:lan box", "limit": 5, "cursor": "c1" });
    assert_eq!(server.question(), ("search_messages".to_owned(), asked));
}

#[tokio::test]
async fn a_message_cannot_control_the_terminal() {
    let server = MailServer::answering(json!({ "thread_id": "t1", "messages": [a_message(), a_message()] })).await;
    let answer = server.run(&["mail", "read", "t1"]).await;
    let message = "Message: m1\nThread: t1\nDate: 2026-10-12T12:30:00Z\nFrom: Lan <lan@customer.example>\n\
                   To: anna@example.com, ben@example.com\nSubject: Order [2J7\n\
                   Attachment: a.pdf (1200 bytes, section 2)\n\nTwo boxes\n]0;goneplease\n";
    assert_eq!(answer.output, format!("{message}\n----\n\n{message}"));
    assert_eq!(server.question(), ("read_thread".to_owned(), json!({ "thread_id": "t1" })));
}

#[tokio::test]
async fn a_message_is_sent_answered_or_kept_as_a_draft() {
    let directory = TempDir::new().expect("a temporary folder");
    let file = |name: &str, content: &str| {
        let path = directory.path().join(name);
        std::fs::write(&path, content).expect("a file can be written");
        path.to_str().expect("the path is text").to_owned()
    };
    let (text, prices) = (file("text.txt", "Two boxes"), file("prices.csv", "a;1"));
    let attachments = json!([{ "file_name": "prices.csv", "content_base64": "YTsx" }]);
    let recipients =
        ["--to", "lan@customer.example", "--to=ben@example.com", "--bcc", "boss@example.com", "--subject", "Offer"];
    let written = ["--text-file", text.as_str(), "--attach", prices.as_str()];
    for (options, tool, expected) in [
        (
            [&recipients[..], &written, &["--key", "offer-1"]].concat(),
            "send_message",
            json!({
                "to": ["lan@customer.example", "ben@example.com"],
                "cc": [],
                "bcc": ["boss@example.com"],
                "subject": "Offer",
                "text": "Two boxes",
                "attachments": attachments,
                "idempotency_key": "offer-1",
            }),
        ),
        (
            vec!["--draft", "--to", "lan@customer.example", "--text", "Two boxes"],
            "create_draft",
            json!({ "to": ["lan@customer.example"], "cc": [], "bcc": [], "text": "Two boxes", "attachments": [] }),
        ),
        (
            vec!["--reply-to", "m1", "--all", "--text", "Yes"],
            "reply",
            json!({ "message_id": "m1", "reply_all": true, "action": "send", "text": "Yes", "attachments": [] }),
        ),
        (
            vec!["--reply-to", "m1", "--draft", "--text", "Yes"],
            "reply",
            json!({ "message_id": "m1", "reply_all": false, "action": "draft", "text": "Yes", "attachments": [] }),
        ),
    ] {
        let result = json!({ "status": "queued", "message_id": "m2", "thread_id": "t1", "note": "It is on its way." });
        let server = MailServer::answering(result).await;
        let answer = server.run(&[&["mail", "send"][..], &options].concat()).await;
        assert_eq!(answer.output, "It is on its way.\nmessage m2\nthread t1\n", "{}", answer.error);
        assert_eq!(server.question(), (tool.to_owned(), expected));
    }
}

#[tokio::test]
async fn waiting_goes_on_until_a_message_comes_or_the_time_is_over() {
    let server = MailServer::answering_with(|call| {
        let answer =
            if call < 2 { json!({ "found": false }) } else { json!({ "found": true, "message": a_message() }) };
        tool_result(&answer, false)
    })
    .await;
    let options = ["--from", "lan", "--subject=Order", "--contains", "code", "--after", "2026-10-12T12:00:00Z"];
    let answer = server.run(&[&["mail", "wait"][..], &options, &["--timeout", "60"]].concat()).await;
    assert!(answer.exit == Exit::Success && answer.output.starts_with("Message: m1\n"), "{}", answer.output);
    assert_eq!(server.0.call_count(), 3);
    let question: Value = serde_json::from_slice(&server.0.calls()[0].body).expect("the question is JSON");
    let arguments = &question["params"]["arguments"];
    assert_eq!((&arguments["from"], &arguments["subject"]), (&json!("lan"), &json!("Order")));
    assert_eq!((&arguments["contains"], &arguments["timeout_seconds"]), (&json!("code"), &json!(50)));
    assert_eq!(arguments["received_after"], "2026-10-12T12:00:00Z");

    let server = MailServer::answering(json!({ "found": false })).await;
    let answer = server.run(&["mail", "wait", "--timeout", "1"]).await;
    assert_eq!((answer.exit, answer.output.as_str()), (Exit::NotReady, ""));
    assert_eq!(answer.error, "No such message came in time.\n");
    let answer = server.run(&["mail", "wait", "--timeout", "1", "--json"]).await;
    assert_eq!((answer.exit, answer.output.as_str()), (Exit::NotReady, "{\"found\":false}\n"));
}

#[tokio::test]
async fn a_refusal_ends_the_command_with_its_reason() {
    let refused = json!("The person did not allow sending.\u{1b}[31m");
    let server = MailServer::answering_with(move |_| tool_result(&refused, true)).await;
    let answer = server.run(&["mail", "send", "--to", "x@y.example", "--text", "x"]).await;
    assert_eq!((answer.exit, answer.output.as_str()), (Exit::Failed, ""));
    assert_eq!(answer.error, "The person did not allow sending.[31m\n");

    for (status, exit) in [(401, Exit::Refused), (404, Exit::Failed), (200, Exit::Failed), (500, Exit::Failed)] {
        let server = MailServer(LoopbackHttp::answering(http_response(status, "nothing useful")).await);
        for arguments in [&["mail", "mailboxes"][..], &["mcp"]] {
            let answer = server.run(arguments).await;
            assert_eq!(answer.exit, exit, "{status}: {}", answer.error);
            assert!(answer.output.is_empty() && !answer.error.is_empty() && !answer.error.contains(KEY));
        }
    }

    let nobody =
        run_with(&["mail", "mailboxes"], &[("EGGMAIL_SERVER", "http://127.0.0.1:1"), ("EGGMAIL_AGENT_KEY", KEY)]);
    assert_eq!(nobody.await.exit, Exit::Failed);
}

#[tokio::test]
async fn the_server_and_the_key_come_from_options_files_or_the_environment() {
    let directory = TempDir::new().expect("a temporary folder");
    let key_file = directory.path().join("key");
    std::fs::write(&key_file, format!("{KEY}\r\n")).expect("a file can be written");
    let key_file = key_file.to_str().expect("the path is text");
    let server = MailServer::answering(json!({ "mailboxes": [] })).await;
    let url = server.0.url("/");
    for (options, variables) in [
        (vec!["--server", &url, "--key-file", key_file], vec![("EGGMAIL_AGENT_KEY", "egmk_other")]),
        (vec!["--server", &url], vec![("EGGMAIL_AGENT_KEY_FILE", key_file), ("EGGMAIL_SERVER", "http://127.0.0.1:1")]),
        (vec![], vec![("EGGMAIL_AGENT_KEY", KEY), ("EGGMAIL_SERVER", url.as_str())]),
    ] {
        let answer = run_with(&[&["mail", "mailboxes"][..], &options].concat(), &variables).await;
        assert_eq!(answer.exit, Exit::Success, "{}", answer.error);
    }

    let expected = format!("Bearer {KEY}");
    assert!(server.0.calls().iter().all(|call| call.header("authorization") == Some(expected.as_str())));
    let key = ("EGGMAIL_AGENT_KEY", KEY);
    for (arguments, variables, told) in [
        (vec!["mail", "mailboxes"], vec![key], "EGGMAIL_SERVER"),
        (vec!["mail", "mailboxes", "--server", &url], vec![], "EGGMAIL_AGENT_KEY"),
        (vec!["mail", "mailboxes", "--server", &url, "--key-file", "no-such-file"], vec![key], "no-such-file"),
        (vec!["mail", "mailboxes", "--server", "ftp://x"], vec![key], "https://mail.example.com"),
        (vec!["mail", "mailboxes", "--server", &url, "--limit", "1"], vec![key], "--limit"),
        (vec!["mail", "list", "--server", &url, "--limit", "many"], vec![key], "whole number"),
        (vec!["mail", "send", "--server", &url, "--to", "x@y.example"], vec![key], "--text-file"),
        (vec!["mail", "read", "--server", &url], vec![key], "Usage: mta mail"),
        (vec!["mail", "erase", "--server", &url], vec![key], "Usage: mta mail"),
        (vec!["mail"], vec![key], "Usage: mta mail"),
        (vec!["mcp", "--server", &url, "more"], vec![key], "Usage: mta mcp"),
    ] {
        let answer = run_with(&arguments, &variables).await;
        assert_eq!(answer.exit, Exit::Usage, "{arguments:?}: {}", answer.error);
        assert!(answer.error.contains(told) && answer.output.is_empty(), "{arguments:?}: {}", answer.error);
    }
}
