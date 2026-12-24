use eggmail_fuzz_targets::{Ending, converse, latin1, transcript};
use eggmail_smtp_protocol::{
    Capabilities, Command, CommandOptions, DataProgress, DataScanner, ParsedReply, PlainCredentials, next_line,
    parse_reply, xtext,
};
use serde_json::{Value, json};

use super::name_of;

const COMMAND_OPTIONS: CommandOptions = CommandOptions { max_line_length: 512, allows_smtp_utf8: true };
const LINE_ENDING_LENGTH: usize = 2;
const READY_FOR_TLS: &str = "220 2.0.0 Ready to start TLS\r\n";
const START_TLS: &str = "STARTTLS\r\n";

pub(crate) fn client(input: &[u8]) -> Value {
    let conversation = converse(input);
    let outcome = match conversation.ending {
        Ending::Delivered => "delivered",
        Ending::NotDelivered => "not delivered",
        Ending::GaveUp(_) => "gave up",
    };
    json!({ "outcome": outcome, "sent": up_to(&latin1(&conversation.sent), START_TLS) })
}

pub(crate) fn session(input: &[u8]) -> Value {
    json!({ "transcript": up_to(&latin1(&transcript(input)), READY_FOR_TLS) })
}

fn up_to<'a>(text: &'a str, last: &str) -> &'a str {
    text.find(last).map_or(text, |start| &text[..start + last.len()])
}

pub(crate) fn protocol(input: &[u8]) -> Value {
    let text = latin1(input);
    let plain = PlainCredentials::parse(input);
    let capability_lines = text.split('\n').map(|line| line.trim_end_matches('\r'));
    json!({
        "lines": lines(input),
        "wholeInput": command(input),
        "reply": reply(input),
        "data": message_data(input),
        "plain": plain.map(|plain| [plain.authorization_id, plain.user_name, plain.password]),
        "xtext": xtext::decode(&text),
        "capabilities": capabilities(&Capabilities::parse(capability_lines)),
    })
}

fn lines(input: &[u8]) -> Value {
    let mut commands = Vec::new();
    let mut rest = input;
    let ending = loop {
        match next_line(rest, COMMAND_OPTIONS.max_line_length) {
            Ok(Some(line)) => {
                commands.push(command(line));
                rest = &rest[line.len() + LINE_ENDING_LENGTH..];
            }
            Ok(None) => break "Incomplete".to_owned(),
            Err(error) => break name_of(error),
        }
    };
    json!({ "commands": commands, "ending": ending })
}

fn command(line: &[u8]) -> Value {
    let command = match Command::parse(line, &COMMAND_OPTIONS) {
        Ok(command) => command,
        Err(error) => return json!({ "error": name_of(error) }),
    };
    let verb = name_of(command.verb());
    match command {
        Command::Helo { client_name } | Command::Ehlo { client_name } => {
            json!({ "verb": verb, "clientName": client_name })
        }
        Command::Auth { mechanism, initial_response } => {
            json!({ "verb": verb, "mechanism": mechanism, "initialResponse": initial_response })
        }
        Command::Bdat(chunk) => json!({ "verb": verb, "size": chunk.size, "isLast": chunk.is_last }),
        Command::Mail { sender, parameters } => json!({
            "verb": verb,
            "sender": sender.as_str(),
            "size": parameters.size,
            "bodyType": name_of(parameters.body_type),
            "smtpUtf8": parameters.smtp_utf8,
            "auth": parameters.auth,
            "envelopeId": parameters.envelope_id,
            "returnsHeadersOnly": parameters.returns_headers_only,
        }),
        Command::Rcpt { recipient, parameters } => json!({
            "verb": verb,
            "recipient": recipient.as_str(),
            "notify": parameters.notify,
            "originalRecipient": parameters.original_recipient,
        }),
        Command::Data
        | Command::Rset
        | Command::Noop
        | Command::Quit
        | Command::Vrfy
        | Command::Expn
        | Command::Help
        | Command::StartTls => json!({ "verb": verb }),
    }
}

fn reply(input: &[u8]) -> Value {
    match parse_reply(input) {
        ParsedReply::Complete { reply, consumed } => json!({
            "code": reply.code(),
            "enhancedCode": reply.enhanced_code(),
            "lines": reply.lines().collect::<Vec<_>>(),
            "consumed": consumed,
        }),
        ParsedReply::NeedsMore => json!({ "ending": "NeedsMore" }),
        ParsedReply::Invalid => json!({ "ending": "Invalid" }),
    }
}

fn message_data(input: &[u8]) -> Value {
    let mut message = Vec::new();
    match DataScanner::new(true).scan(input, &mut message) {
        Ok(DataProgress::NeedsMore) => json!({ "ending": "NeedsMore", "message": latin1(&message) }),
        Ok(DataProgress::Complete { consumed }) => json!({ "consumed": consumed, "message": latin1(&message) }),
        Err(violation) => json!({ "ending": name_of(violation) }),
    }
}

fn capabilities(capabilities: &Capabilities) -> Value {
    json!({
        "pipelining": capabilities.pipelining,
        "eightBitMime": capabilities.eight_bit_mime,
        "binaryMime": capabilities.binary_mime,
        "enhancedStatusCodes": capabilities.enhanced_status_codes,
        "startTls": capabilities.start_tls,
        "smtpUtf8": capabilities.smtp_utf8,
        "chunking": capabilities.chunking,
        "deliveryReports": capabilities.delivery_reports,
        "requireTls": capabilities.require_tls,
        "maxMessageSize": capabilities.max_message_size,
        "authMechanisms": capabilities.auth_mechanisms,
    })
}
