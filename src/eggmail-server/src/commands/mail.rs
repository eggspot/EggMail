use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_mcp::remote::{RemoteError, RemoteServer};
use eggmail_mcp::tools::MailTool;
use eggmail_mcp::{ContentBlock, JsonObject};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::options::{take_flag, take_value, take_values, take_word};
use super::{Console, Exit, Outcome, Refusal, agent_server};
use crate::settings::layers::SettingInputs;

const USAGE: &str = "Usage: mta mail COMMAND [--mailbox ADDRESS] [--json] [--server URL] [--key-file FILE]
  mailboxes                         the mailboxes this key may use
  list [--query TEXT] [--limit N] [--cursor C]
  read THREAD_ID
  send --to ADDRESS... [--cc A] [--bcc A] --subject S  (--text T | --text-file FILE)
       [--attach FILE...] [--key K] [--draft]
  send --reply-to MESSAGE_ID [--all] (--text T | --text-file FILE) [--attach FILE...] [--key K] [--draft]
  wait [--from T] [--subject T] [--contains T] [--after TIME] [--timeout SECONDS]";
const LONGEST_CALL: Duration = Duration::from_secs(50);
const DEFAULT_WAIT_SECONDS: u64 = 300;
const LONGEST_WAIT_SECONDS: u64 = 24 * 60 * 60;

struct Told {
    json: String,
    value: Value,
}

struct MailCommand {
    server: RemoteServer,
    arguments: JsonObject,
}

pub async fn run(mut inputs: SettingInputs, console: &mut Console<'_>) -> Outcome {
    let verb = take_word(&mut inputs.arguments, &["mailboxes", "list", "read", "send", "wait"]);
    let verb = verb.ok_or_else(|| Refusal::usage(USAGE))?;
    let server = agent_server::connect(&mut inputs)?;
    let mut options = inputs.arguments;
    let as_json = take_flag(&mut options, "--json");
    let mut command = MailCommand { server, arguments: JsonObject::new() };
    if verb != "mailboxes" {
        command.take("mailbox", &mut options, "--mailbox");
    }

    let (told, text) = match verb {
        "mailboxes" => {
            nothing_left(&options)?;
            let told = command.ask(MailTool::ListMailboxes).await?;
            let text = mailboxes_text(&told.value);
            (told, text)
        }
        "list" => {
            command.take("query", &mut options, "--query");
            command.take("cursor", &mut options, "--cursor");
            if let Some(limit) = take_number(&mut options, "--limit")? {
                command.arguments.insert("limit".to_owned(), limit.into());
            }

            nothing_left(&options)?;
            let told = command.ask(MailTool::SearchMessages).await?;
            let text = found_text(&told.value);
            (told, text)
        }
        "read" => {
            let thread_id = options.pop().filter(|id| !id.starts_with("--")).ok_or_else(|| Refusal::usage(USAGE))?;
            command.arguments.insert("thread_id".to_owned(), thread_id.into());
            nothing_left(&options)?;
            let told = command.ask(MailTool::ReadThread).await?;
            let text = messages_text(&told.value["messages"]);
            (told, text)
        }
        "send" => {
            let tool = command.take_message(&mut options)?;
            nothing_left(&options)?;
            let told = command.ask(tool).await?;
            let text = written_text(&told.value);
            (told, text)
        }
        _ => {
            for (name, option) in [
                ("from", "--from"),
                ("subject", "--subject"),
                ("contains", "--contains"),
                ("received_after", "--after"),
            ] {
                command.take(name, &mut options, option);
            }

            let seconds = take_number(&mut options, "--timeout")?.unwrap_or(DEFAULT_WAIT_SECONDS);
            nothing_left(&options)?;
            let told = command.wait(Duration::from_secs(seconds.clamp(1, LONGEST_WAIT_SECONDS))).await?;
            let text = match &told.value["message"] {
                Value::Null => {
                    if as_json {
                        console.say(&told.json);
                    }

                    return Err(Refusal { exit: Exit::NotReady, message: "No such message came in time.".to_owned() });
                }
                message => message_text(message),
            };
            (told, text)
        }
    };
    console.say(if as_json { told.json } else { text.trim_end().to_owned() });
    Ok(Exit::Success)
}

impl MailCommand {
    fn take(&mut self, name: &str, options: &mut Vec<String>, option: &str) {
        if let Some(value) = take_value(options, option) {
            self.arguments.insert(name.to_owned(), value.into());
        }
    }

    fn take_message(&mut self, options: &mut Vec<String>) -> Outcome<MailTool> {
        let is_draft = take_flag(options, "--draft");
        self.take("message_id", options, "--reply-to");
        self.arguments.insert("text".to_owned(), take_text(options)?.into());
        let files = take_values(options, "--attach");
        let attachments = files.iter().map(|file| attached(Path::new(file))).collect::<Outcome<Vec<_>>>()?;
        self.arguments.insert("attachments".to_owned(), attachments.into());
        let is_reply = self.arguments.contains_key("message_id");
        if is_reply || !is_draft {
            self.take("idempotency_key", options, "--key");
        }

        if is_reply {
            self.arguments.insert("reply_all".to_owned(), take_flag(options, "--all").into());
            self.arguments.insert("action".to_owned(), if is_draft { "draft" } else { "send" }.into());
            return Ok(MailTool::Reply);
        }

        self.take("subject", options, "--subject");
        for (name, option) in [("to", "--to"), ("cc", "--cc"), ("bcc", "--bcc")] {
            self.arguments.insert(name.to_owned(), take_values(options, option).into());
        }

        Ok(if is_draft { MailTool::CreateDraft } else { MailTool::SendMessage })
    }

    async fn ask(&self, tool: MailTool) -> Outcome<Told> {
        let result = self.server.call_tool(tool.name(), self.arguments.clone()).await?;
        let json = result.content.first().and_then(ContentBlock::as_text).map(|content| content.text.clone());
        let json = json.unwrap_or_default();
        if result.is_error == Some(true) {
            return Err(Refusal::failed(printable(&json)));
        }

        let value = serde_json::from_str(&json).map_err(|_| RemoteError::NotUnderstood)?;
        Ok(Told { json, value })
    }

    async fn wait(&mut self, longest: Duration) -> Outcome<Told> {
        let deadline = Instant::now() + longest;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let seconds = remaining.min(LONGEST_CALL).as_secs().max(1);
            self.arguments.insert("timeout_seconds".to_owned(), seconds.into());
            let told = self.ask(MailTool::WaitForMessage).await?;
            if told.value["found"] == true || Instant::now() + Duration::from_secs(1) > deadline {
                return Ok(told);
            }
        }
    }
}

fn nothing_left(options: &[String]) -> Outcome<()> {
    match options {
        [] => Ok(()),
        [first, ..] => Err(Refusal::usage(format!("Not understood here: {}\n{USAGE}", printable(first)))),
    }
}

fn take_number(options: &mut Vec<String>, option: &str) -> Outcome<Option<u64>> {
    let number = take_value(options, option).map(|text| text.parse());
    number.transpose().map_err(|_| Refusal::usage(format!("{option} needs a whole number.")))
}

fn take_text(options: &mut Vec<String>) -> Outcome<String> {
    let (text, file) = (take_value(options, "--text"), take_value(options, "--text-file"));
    match (text, file) {
        (Some(text), None) => Ok(text),
        (None, Some(file)) if file == "-" => {
            std::io::read_to_string(std::io::stdin()).map_err(|error| Refusal::failed(error.to_string()))
        }
        (None, Some(file)) => {
            let unreadable = |error| Refusal::usage(format!("The file {file} cannot be read: {error}."));
            std::fs::read_to_string(&file).map_err(unreadable)
        }
        _ => Err(Refusal::usage("Give the message with --text, or with --text-file FILE (- for standard input).")),
    }
}

fn attached(file: &Path) -> Outcome<Value> {
    let unreadable = |error| Refusal::usage(format!("The file {} cannot be read: {error}.", file.display()));
    let content = std::fs::read(file).map_err(unreadable)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    Ok(json!({ "file_name": name, "content_base64": STANDARD.encode(content) }))
}

pub(super) fn printable(text: &str) -> String {
    text.chars().filter(|character| !character.is_control() || matches!(character, '\n' | '\t')).collect()
}

fn line(value: &Value) -> String {
    let text = match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    printable(&text).replace(['\n', '\t'], " ")
}

fn each(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn listed(value: &Value) -> String {
    each(value).iter().map(line).collect::<Vec<_>>().join(", ")
}

fn mailboxes_text(answer: &Value) -> String {
    let mut text = String::new();
    for mailbox in each(&answer["mailboxes"]) {
        let (address, unread, sending) = (&mailbox["address"], &mailbox["unread"], &mailbox["may_send"]);
        let _ = writeln!(text, "{}  unread: {}  sending: {}", line(address), line(unread), line(sending));
    }

    text
}

fn found_text(answer: &Value) -> String {
    let mut text = String::new();
    for message in each(&answer["messages"]) {
        let mark = if message["is_unread"] == true { "*" } else { " " };
        let (at, from, subject) = (&message["received_at"], &message["from"], &message["subject"]);
        let _ = writeln!(text, "{mark} {}  {}  {}", line(at), line(from), line(subject));
        let _ = writeln!(text, "    thread {}  message {}", line(&message["thread_id"]), line(&message["message_id"]));
    }

    if let Some(cursor) = answer["next_cursor"].as_str() {
        let _ = writeln!(text, "There is more: --cursor {}", printable(cursor));
    }

    text
}

fn messages_text(messages: &Value) -> String {
    each(messages).iter().map(message_text).collect::<Vec<_>>().join("\n----\n\n")
}

fn message_text(message: &Value) -> String {
    let mut text = String::new();
    let mut header = |name: &str, value: String| {
        if !value.is_empty() {
            let _ = writeln!(text, "{name}: {value}");
        }
    };
    header("Message", line(&message["message_id"]));
    header("Thread", line(&message["thread_id"]));
    header("Date", line(&message["received_at"]));
    header("From", line(&message["from"]));
    header("To", listed(&message["to"]));
    header("Cc", listed(&message["cc"]));
    header("Subject", line(&message["subject"]));
    for attachment in each(&message["attachments"]) {
        let size = line(&attachment["size"]);
        let name = line(&attachment["file_name"]);
        header("Attachment", format!("{name} ({size} bytes, section {})", line(&attachment["section"])));
    }

    let _ = writeln!(text, "\n{}", printable(message["text"].as_str().unwrap_or_default()).trim_end());
    text
}

fn written_text(answer: &Value) -> String {
    let mut text = format!("{}\n", line(&answer["note"]));
    for (name, label) in [("message_id", "message"), ("draft_id", "draft"), ("thread_id", "thread")] {
        if let Some(id) = answer[name].as_str() {
            let _ = writeln!(text, "{label} {}", printable(id));
        }
    }

    text
}
