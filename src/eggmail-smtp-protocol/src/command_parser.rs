use eggmail_core::EmailAddress;

use crate::command::{BodyType, Chunk, Command, CommandError, CommandOptions, MailParameters, RcptParameters, Verb};
use crate::line_scanner::LINE_ENDING_LENGTH;

const MAX_CLIENT_NAME_LENGTH: usize = 255;
const MAX_ENVELOPE_ID_LENGTH: usize = 100;
const MAX_CHUNK_SIZE_DIGITS: usize = 12;

const VERBS: &[(&[u8], Verb)] = &[
    (b"MAIL", Verb::Mail),
    (b"RCPT", Verb::Rcpt),
    (b"DATA", Verb::Data),
    (b"BDAT", Verb::Bdat),
    (b"EHLO", Verb::Ehlo),
    (b"HELO", Verb::Helo),
    (b"RSET", Verb::Rset),
    (b"NOOP", Verb::Noop),
    (b"QUIT", Verb::Quit),
    (b"VRFY", Verb::Vrfy),
    (b"EXPN", Verb::Expn),
    (b"HELP", Verb::Help),
    (b"STARTTLS", Verb::StartTls),
    (b"AUTH", Verb::Auth),
];

pub(crate) fn parse(line: &[u8], options: &CommandOptions) -> Result<Command, CommandError> {
    if line.len() + LINE_ENDING_LENGTH > options.max_line_length {
        return Err(CommandError::LineTooLong);
    }

    if line.iter().any(|byte| byte.is_ascii_control() && *byte != b'\t') {
        return Err(CommandError::InvalidCharacter);
    }

    let (word, arguments) = split_word(line);
    let arguments = trim_start(arguments);
    let verb = VERBS.iter().find(|(name, _)| name.eq_ignore_ascii_case(word)).map(|(_, verb)| *verb);
    match verb.ok_or(CommandError::UnknownCommand)? {
        Verb::Helo => Ok(Command::Helo { client_name: client_name(arguments)? }),
        Verb::Ehlo => Ok(Command::Ehlo { client_name: client_name(arguments)? }),
        Verb::Mail => mail(arguments, options),
        Verb::Rcpt => rcpt(arguments, options),
        Verb::Bdat => bdat(arguments),
        Verb::Auth => auth(arguments),
        Verb::Data => without_arguments(arguments, Command::Data),
        Verb::Rset => without_arguments(arguments, Command::Rset),
        Verb::Quit => without_arguments(arguments, Command::Quit),
        Verb::StartTls => without_arguments(arguments, Command::StartTls),
        Verb::Noop => Ok(Command::Noop),
        Verb::Help => Ok(Command::Help),
        Verb::Vrfy => Ok(Command::Vrfy),
        Verb::Expn => Ok(Command::Expn),
    }
}

fn without_arguments(arguments: &[u8], command: Command) -> Result<Command, CommandError> {
    if arguments.is_empty() { Ok(command) } else { Err(CommandError::Syntax) }
}

fn client_name(arguments: &[u8]) -> Result<String, CommandError> {
    let name = trim_end(arguments);
    let is_literal = name.starts_with(b"[") && name.ends_with(b"]");
    let is_safe = |byte: &u8| !matches!(byte, b' ' | b'\t' | b'<' | b'>' | b'"' | b'\\' | b'(' | b')');
    let is_valid = !name.is_empty()
        && name.len() <= MAX_CLIENT_NAME_LENGTH
        && if is_literal { !name.contains(&b' ') } else { name[0] != b'[' && name.iter().all(is_safe) };
    if is_valid { Ok(String::from_utf8_lossy(name).into_owned()) } else { Err(CommandError::Syntax) }
}

fn mail(arguments: &[u8], options: &CommandOptions) -> Result<Command, CommandError> {
    let path = strip_keyword(arguments, b"FROM:")?;
    let (path, rest) = split_path(trim_start(path))?;
    let sender = if path.is_empty() { EmailAddress::null() } else { address(path, options)? };
    let mut parameters = MailParameters::default();
    let mut seen_names: Vec<&[u8]> = Vec::new();
    for parameter in Parameters(rest) {
        if seen_names.iter().any(|name| name.eq_ignore_ascii_case(parameter.name)) {
            return Err(CommandError::BadParameter);
        }

        seen_names.push(parameter.name);
        add_mail_parameter(&mut parameters, &parameter, options)?;
    }

    if sender.is_international() && !parameters.smtp_utf8 {
        return Err(CommandError::BadParameter);
    }

    Ok(Command::Mail { sender, parameters })
}

fn add_mail_parameter(
    parameters: &mut MailParameters,
    parameter: &Parameter<'_>,
    options: &CommandOptions,
) -> Result<(), CommandError> {
    match parameter.name.to_ascii_uppercase().as_slice() {
        b"SIZE" => parameters.size = Some(number(parameter.value()?).ok_or(CommandError::BadParameter)?),
        b"BODY" => {
            parameters.body_type = match parameter.value()?.to_ascii_uppercase().as_slice() {
                b"7BIT" => BodyType::SevenBit,
                b"8BITMIME" => BodyType::EightBitMime,
                b"BINARYMIME" => BodyType::BinaryMime,
                _ => return Err(CommandError::BadParameter),
            }
        }
        b"SMTPUTF8" => {
            if parameter.value.is_some() || !options.allows_smtp_utf8 {
                return Err(CommandError::BadParameter);
            }

            parameters.smtp_utf8 = true;
        }
        b"AUTH" => parameters.auth = Some(parameter.ascii_value()?),
        b"ENVID" => {
            let envelope_id = parameter.ascii_value()?;
            if envelope_id.len() > MAX_ENVELOPE_ID_LENGTH {
                return Err(CommandError::BadParameter);
            }

            parameters.envelope_id = Some(envelope_id);
        }
        b"RET" => {
            parameters.returns_headers_only = match parameter.value()?.to_ascii_uppercase().as_slice() {
                b"HDRS" => true,
                b"FULL" => false,
                _ => return Err(CommandError::BadParameter),
            }
        }
        _ => return Err(CommandError::ParameterNotImplemented),
    }

    Ok(())
}

fn rcpt(arguments: &[u8], options: &CommandOptions) -> Result<Command, CommandError> {
    let path = strip_keyword(arguments, b"TO:")?;
    let (path, rest) = split_path(trim_start(path))?;
    let recipient = address(path, options)?;
    let mut parameters = RcptParameters::default();
    for parameter in Parameters(rest) {
        let value = parameter.value()?;
        match parameter.name.to_ascii_uppercase().as_slice() {
            b"NOTIFY" => parameters.notify = Some(parameter.ascii_value()?),
            b"ORCPT" => parameters.original_recipient = Some(utf8(value).ok_or(CommandError::BadParameter)?),
            _ => return Err(CommandError::ParameterNotImplemented),
        }
    }

    Ok(Command::Rcpt { recipient, parameters })
}

fn bdat(arguments: &[u8]) -> Result<Command, CommandError> {
    let (size, rest) = split_word(trim_end(arguments));
    let is_last = match trim_start(rest) {
        [] => false,
        word if word.eq_ignore_ascii_case(b"LAST") => true,
        _ => return Err(CommandError::UnknownChunkSize),
    };
    let size = number(size).filter(|_| size.len() <= MAX_CHUNK_SIZE_DIGITS).ok_or(CommandError::UnknownChunkSize)?;
    Ok(Command::Bdat(Chunk { size, is_last }))
}

fn auth(arguments: &[u8]) -> Result<Command, CommandError> {
    let (mechanism, rest) = split_word(trim_end(arguments));
    let response = trim_start(rest);
    let is_mechanism = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    if mechanism.is_empty() || !mechanism.iter().all(is_mechanism) || response.contains(&b' ') {
        return Err(CommandError::Syntax);
    }

    let response = ascii(response).ok_or(CommandError::Syntax)?;
    Ok(Command::Auth {
        mechanism: String::from_utf8_lossy(mechanism).to_ascii_uppercase(),
        initial_response: Some(response).filter(|response| !response.is_empty()),
    })
}

fn split_path(text: &[u8]) -> Result<(&[u8], &[u8]), CommandError> {
    let path = text.strip_prefix(b"<").ok_or(CommandError::Syntax)?;
    let end = end_of_path(path).ok_or(CommandError::Syntax)?;
    let rest = &path[end + 1..];
    if !rest.is_empty() && !rest.starts_with(b" ") {
        return Err(CommandError::Syntax);
    }

    Ok((&path[..end], rest))
}

fn end_of_path(path: &[u8]) -> Option<usize> {
    let mut is_quoted = false;
    let mut is_escaped = false;
    path.iter().position(|byte| {
        match (is_quoted, is_escaped, byte) {
            (true, true, _) => is_escaped = false,
            (true, false, b'\\') => is_escaped = true,
            (_, _, b'"') => is_quoted = !is_quoted,
            _ => {}
        }

        !is_quoted && *byte == b'>'
    })
}

fn address(path: &[u8], options: &CommandOptions) -> Result<EmailAddress, CommandError> {
    let mailbox = without_source_route(path).ok_or(CommandError::Syntax)?;
    let mailbox = std::str::from_utf8(mailbox).map_err(|_| CommandError::Syntax)?;
    EmailAddress::parse(mailbox, options.allows_smtp_utf8).map_err(|_| CommandError::Syntax)
}

fn without_source_route(path: &[u8]) -> Option<&[u8]> {
    if !path.starts_with(b"@") {
        return Some(path);
    }

    let end = path.iter().position(|byte| *byte == b':')?;
    Some(&path[end + 1..])
}

struct Parameter<'a> {
    name: &'a [u8],
    value: Option<&'a [u8]>,
}

impl<'a> Parameter<'a> {
    fn value(&self) -> Result<&'a [u8], CommandError> {
        self.value.ok_or(CommandError::BadParameter)
    }

    fn ascii_value(&self) -> Result<String, CommandError> {
        ascii(self.value()?).ok_or(CommandError::BadParameter)
    }
}

struct Parameters<'a>(&'a [u8]);

impl<'a> Iterator for Parameters<'a> {
    type Item = Parameter<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let (token, rest) = split_word(trim_start(self.0));
        self.0 = rest;
        if token.is_empty() {
            return None;
        }

        match token.iter().position(|byte| *byte == b'=') {
            Some(end) => Some(Parameter { name: &token[..end], value: Some(&token[end + 1..]) }),
            None => Some(Parameter { name: token, value: None }),
        }
    }
}

fn strip_keyword<'a>(text: &'a [u8], keyword: &[u8]) -> Result<&'a [u8], CommandError> {
    match text.split_at_checked(keyword.len()) {
        Some((start, rest)) if start.eq_ignore_ascii_case(keyword) => Ok(rest),
        _ => Err(CommandError::Syntax),
    }
}

fn split_word(text: &[u8]) -> (&[u8], &[u8]) {
    match text.iter().position(|byte| *byte == b' ') {
        Some(end) => (&text[..end], &text[end + 1..]),
        None => (text, &[]),
    }
}

fn number(digits: &[u8]) -> Option<u64> {
    if !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }

    std::str::from_utf8(digits).ok()?.parse().ok()
}

fn ascii(text: &[u8]) -> Option<String> {
    if text.is_ascii() { utf8(text) } else { None }
}

fn utf8(text: &[u8]) -> Option<String> {
    std::str::from_utf8(text).ok().map(str::to_owned)
}

fn is_blank(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

fn trim_start(text: &[u8]) -> &[u8] {
    let start = text.iter().position(|byte| !is_blank(*byte)).unwrap_or(text.len());
    &text[start..]
}

fn trim_end(text: &[u8]) -> &[u8] {
    let end = text.iter().rposition(|byte| !is_blank(*byte)).map_or(0, |last| last + 1);
    &text[..end]
}
