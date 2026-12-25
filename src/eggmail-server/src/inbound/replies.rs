use eggmail_smtp_protocol::Reply;

pub const RELAY_DENIED: Reply = Reply::fixed(550, Some("5.7.1"), "Relaying denied");
pub const UNKNOWN_MAILBOX: Reply = Reply::fixed(550, Some("5.1.1"), "Mailbox unavailable");
pub const MAILBOX_DISABLED: Reply = Reply::fixed(450, Some("4.2.1"), "Mailbox disabled, try again later");
pub const TOO_MANY_MESSAGES: Reply = Reply::fixed(450, Some("4.7.1"), "Too many messages, try again later");
pub const TOO_MANY_RECIPIENTS_FOR_SIZE: Reply = Reply::fixed(452, Some("4.5.3"), "Too many recipients for this size");
pub const MIXED_RECIPIENTS: Reply =
    Reply::fixed(452, Some("4.5.3"), "Cannot mix these recipients in one transaction, send them separately");
pub const MAILBOX_FULL: Reply = Reply::fixed(452, Some("4.2.2"), "Mailbox full, try again later");
pub const SERVER_OFFLINE: Reply =
    Reply::fixed(451, Some("4.4.1"), "The server of this address is offline, try again later");
pub const REFUSED_AS_SPAM: Reply = Reply::fixed(550, Some("5.7.1"), "Message refused as spam");
pub const SPAM_TRY_LATER: Reply = Reply::fixed(451, Some("4.7.1"), "Try again later");
pub const VIRUS_SCAN_TRY_LATER: Reply =
    Reply::fixed(451, Some("4.7.1"), "The message could not be checked, try again later");
pub const MESSAGE_TOO_BIG: Reply = Reply::fixed(552, Some("5.3.4"), "Message too big");
pub const BUSY: Reply = Reply::fixed(451, Some("4.7.0"), "Server busy, try again later");
pub const AUTHENTICATION_TRY_LATER: Reply =
    Reply::fixed(451, Some("4.7.0"), "Temporary authentication failure, try again later");
pub const TOO_MANY_HOPS: Reply = Reply::fixed(554, Some("5.4.6"), "Too many hops");
pub const HEADERS_TOO_LARGE: Reply = Reply::fixed(554, Some("5.6.0"), "Header section too large");
pub const STARTS_WITH_WHITE_SPACE: Reply =
    Reply::fixed(554, Some("5.6.0"), "Malformed message: it starts with white space");
pub const NO_USABLE_FROM: Reply = Reply::fixed(554, Some("5.6.0"), "No usable From address");
pub const TOO_MANY_FROM_ADDRESSES: Reply = Reply::fixed(554, Some("5.6.0"), "Too many From addresses");
