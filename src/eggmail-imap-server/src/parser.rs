mod fetch_items;
mod folder_commands;
mod search_keys;
#[cfg(test)]
mod tests;

use bytes::Bytes;
use eggmail_mime::date;
use time::OffsetDateTime;

use crate::command::{Appending, Command, Copying, NumberSet, Numbering, Request, StoreMode, Storing};
use crate::flags::FlagSet;
use crate::mailbox_name;
use crate::tokens::{Parsed, SyntaxError, Tokens};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BadCommand {
    pub tag: Option<String>,
    pub reason: &'static str,
}

pub fn parse(line: Bytes) -> Result<Request, BadCommand> {
    let mut tokens = Tokens::new(line);
    let tag = tokens.tag().map_err(|error| BadCommand { tag: None, reason: error.0 })?;
    match command(&mut tokens) {
        Ok(command) => Ok(Request { tag, command }),
        Err(SyntaxError(reason)) => Err(BadCommand { tag: Some(tag), reason }),
    }
}

fn command(tokens: &mut Tokens) -> Parsed<Command> {
    tokens.space()?;
    let name = tokens.name()?;
    let command = match name.as_str() {
        "CAPABILITY" => Command::Capability,
        "NOOP" => Command::Noop,
        "CHECK" => Command::Check,
        "LOGOUT" => Command::Logout,
        "STARTTLS" => Command::StartTls,
        "NAMESPACE" => Command::Namespace,
        "IDLE" => Command::Idle,
        "CLOSE" => Command::Close,
        "UNSELECT" => Command::Unselect,
        "EXPUNGE" => Command::Expunge { uids: None },
        name => {
            tokens.space()?;
            with_arguments(name, tokens)?
        }
    };
    tokens.end()?;
    Ok(command)
}

fn with_arguments(name: &str, tokens: &mut Tokens) -> Parsed<Command> {
    match name {
        "ID" => identify(tokens),
        "AUTHENTICATE" => authenticate(tokens),
        "LOGIN" => login(tokens),
        "ENABLE" => enable(tokens),
        "SELECT" => folder_commands::select(tokens, false),
        "EXAMINE" => folder_commands::select(tokens, true),
        "CREATE" => folder(tokens).map(Command::Create),
        "DELETE" => folder(tokens).map(Command::Delete),
        "RENAME" => folder_commands::rename(tokens),
        "SUBSCRIBE" => folder(tokens).map(|folder| Command::SetSubscribed { folder, is_subscribed: true }),
        "UNSUBSCRIBE" => folder(tokens).map(|folder| Command::SetSubscribed { folder, is_subscribed: false }),
        "LIST" => folder_commands::list(tokens),
        "LSUB" => folder_commands::lsub(tokens),
        "STATUS" => folder_commands::status(tokens),
        "APPEND" => append(tokens),
        "GETQUOTA" => tokens.astring().map(|root| Command::GetQuota { root }),
        "GETQUOTAROOT" => folder(tokens).map(|folder| Command::GetQuotaRoot { folder }),
        "UID" => {
            let name = tokens.name()?;
            tokens.space()?;
            if name == "EXPUNGE" {
                return numbers(tokens).map(|uids| Command::Expunge { uids: Some(uids) });
            }

            on_messages(&name, tokens, Numbering::Uid)
        }
        name => on_messages(name, tokens, Numbering::Sequence),
    }
}

fn on_messages(name: &str, tokens: &mut Tokens, numbering: Numbering) -> Parsed<Command> {
    match name {
        "SEARCH" => search_keys::search(tokens, numbering),
        "FETCH" => fetch_items::fetch(tokens, numbering),
        "STORE" => store(tokens, numbering),
        "COPY" => copy(tokens, numbering, false),
        "MOVE" => copy(tokens, numbering, true),
        _ => Err(SyntaxError("This command is not known here")),
    }
}

fn folder(tokens: &mut Tokens) -> Parsed<String> {
    folder_named(&tokens.astring()?)
}

fn folder_named(name: &str) -> Parsed<String> {
    mailbox_name::of_client(name).ok_or(SyntaxError("The folder name is not in modified UTF-7"))
}

fn numbers(tokens: &mut Tokens) -> Parsed<NumberSet> {
    NumberSet::parse(&tokens.number_set()?).ok_or(SyntaxError("The set of message numbers is not valid"))
}

fn identify(tokens: &mut Tokens) -> Parsed<Command> {
    if !tokens.skip("NIL") {
        tokens.list(|tokens| if tokens.skip("NIL") { Ok(String::new()) } else { tokens.astring() })?;
    }

    Ok(Command::Identify)
}

fn authenticate(tokens: &mut Tokens) -> Parsed<Command> {
    let mechanism = tokens.name()?;
    let initial_response = if tokens.peek().is_some() {
        tokens.space()?;
        Some(tokens.astring()?)
    } else {
        None
    };
    Ok(Command::Authenticate { mechanism, initial_response })
}

fn login(tokens: &mut Tokens) -> Parsed<Command> {
    let user_name = tokens.astring()?;
    tokens.space()?;
    Ok(Command::Login { user_name, password: tokens.astring()? })
}

fn enable(tokens: &mut Tokens) -> Parsed<Command> {
    let mut capabilities = vec![tokens.name()?];
    while tokens.peek().is_some() {
        tokens.space()?;
        capabilities.push(tokens.name()?);
    }

    Ok(Command::Enable(capabilities))
}

fn flags(tokens: &mut Tokens) -> Parsed<FlagSet> {
    let mut flags = FlagSet::default();
    if tokens.peek() == Some(b'(') {
        tokens.list(Tokens::flag)?.into_iter().for_each(|name| flags.add_named(name));
        return Ok(flags);
    }

    flags.add_named(tokens.flag()?);
    while tokens.peek().is_some() {
        tokens.space()?;
        flags.add_named(tokens.flag()?);
    }

    Ok(flags)
}

fn append(tokens: &mut Tokens) -> Parsed<Command> {
    let folder = folder(tokens)?;
    tokens.space()?;
    let mut given_flags = FlagSet::default();
    if tokens.peek() == Some(b'(') {
        given_flags = flags(tokens)?;
        tokens.space()?;
    }

    let mut received_at = None;
    if tokens.peek() == Some(b'"') {
        received_at = Some(date_time(&tokens.quoted()?)?);
        tokens.space()?;
    }

    let message = tokens.literal()?;
    Ok(Command::Append(Box::new(Appending { folder, flags: given_flags, received_at, message })))
}

fn date_time(text: &str) -> Parsed<OffsetDateTime> {
    date::parse(&text.replacen('-', " ", 2)).ok_or(SyntaxError("The date and time are not valid"))
}

fn copy(tokens: &mut Tokens, numbering: Numbering, moves: bool) -> Parsed<Command> {
    let messages = numbers(tokens)?;
    tokens.space()?;
    Ok(Command::Copy(Copying { messages, numbering, folder: folder(tokens)?, moves }))
}

fn store(tokens: &mut Tokens, numbering: Numbering) -> Parsed<Command> {
    let messages = numbers(tokens)?;
    tokens.space()?;
    let mut unchanged_since = None;
    if tokens.skip("(") {
        tokens.expect("UNCHANGEDSINCE ", "This STORE modifier is not known")?;
        unchanged_since = Some(tokens.number64()?);
        tokens.expect(")", "A list is not finished")?;
        tokens.space()?;
    }

    let mode = if tokens.skip("+") {
        StoreMode::Add
    } else if tokens.skip("-") {
        StoreMode::Remove
    } else {
        StoreMode::Replace
    };
    tokens.expect("FLAGS", "FLAGS is expected here")?;
    let is_silent = tokens.skip(".SILENT");
    tokens.space()?;
    let flags = flags(tokens)?;
    Ok(Command::Store(Storing { messages, numbering, mode, flags, is_silent, unchanged_since }))
}
