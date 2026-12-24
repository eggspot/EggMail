use eggmail_core::EmailAddress;

use crate::command_parser;
use crate::replies;
use crate::reply::Reply;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verb {
    Helo,
    Ehlo,
    Mail,
    Rcpt,
    Data,
    Bdat,
    Rset,
    Noop,
    Quit,
    Vrfy,
    Expn,
    Help,
    StartTls,
    Auth,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BodyType {
    #[default]
    SevenBit,
    EightBitMime,
    BinaryMime,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MailParameters {
    pub size: Option<u64>,
    pub body_type: BodyType,
    pub smtp_utf8: bool,
    pub auth: Option<String>,
    pub envelope_id: Option<String>,
    pub returns_headers_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RcptParameters {
    pub notify: Option<String>,
    pub original_recipient: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub size: u64,
    pub is_last: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Helo { client_name: String },
    Ehlo { client_name: String },
    Mail { sender: EmailAddress, parameters: MailParameters },
    Rcpt { recipient: EmailAddress, parameters: RcptParameters },
    Data,
    Bdat(Chunk),
    Rset,
    Noop,
    Quit,
    Vrfy,
    Expn,
    Help,
    StartTls,
    Auth { mechanism: String, initial_response: Option<String> },
}

impl Command {
    pub fn parse(line: &[u8], options: &CommandOptions) -> Result<Self, CommandError> {
        command_parser::parse(line, options)
    }

    pub fn verb(&self) -> Verb {
        match self {
            Self::Helo { .. } => Verb::Helo,
            Self::Ehlo { .. } => Verb::Ehlo,
            Self::Mail { .. } => Verb::Mail,
            Self::Rcpt { .. } => Verb::Rcpt,
            Self::Data => Verb::Data,
            Self::Bdat(_) => Verb::Bdat,
            Self::Rset => Verb::Rset,
            Self::Noop => Verb::Noop,
            Self::Quit => Verb::Quit,
            Self::Vrfy => Verb::Vrfy,
            Self::Expn => Verb::Expn,
            Self::Help => Verb::Help,
            Self::StartTls => Verb::StartTls,
            Self::Auth { .. } => Verb::Auth,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandOptions {
    pub max_line_length: usize,
    pub allows_smtp_utf8: bool,
}

impl Default for CommandOptions {
    fn default() -> Self {
        Self { max_line_length: 2048, allows_smtp_utf8: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandError {
    UnknownCommand,
    Syntax,
    BadParameter,
    ParameterNotImplemented,
    LineTooLong,
    InvalidCharacter,
    UnknownChunkSize,
}

impl CommandError {
    pub fn reply(self) -> Reply {
        match self {
            Self::UnknownCommand => replies::SYNTAX_ERROR,
            Self::ParameterNotImplemented => replies::PARAMETER_NOT_IMPLEMENTED,
            Self::LineTooLong => replies::LINE_TOO_LONG,
            Self::Syntax | Self::BadParameter | Self::InvalidCharacter | Self::UnknownChunkSize => {
                replies::ARGUMENT_SYNTAX_ERROR
            }
        }
    }
}
