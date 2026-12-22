use crate::reply::Reply;

pub const OK: Reply = Reply::fixed(250, Some("2.0.0"), "OK");
pub const SENDER_OK: Reply = Reply::fixed(250, Some("2.1.0"), "Sender OK");
pub const RECIPIENT_OK: Reply = Reply::fixed(250, Some("2.1.5"), "Recipient OK");
pub const RESET_OK: Reply = Reply::fixed(250, Some("2.0.0"), "Reset OK");
pub const START_DATA: Reply = Reply::fixed(354, None, "End data with <CR><LF>.<CR><LF>");
pub const BYE: Reply = Reply::fixed(221, Some("2.0.0"), "Bye");
pub const READY_FOR_TLS: Reply = Reply::fixed(220, Some("2.0.0"), "Ready to start TLS");
pub const AUTH_OK: Reply = Reply::fixed(235, Some("2.7.0"), "Authentication successful");
pub const SYNTAX_ERROR: Reply = Reply::fixed(500, Some("5.5.2"), "Syntax error, command unrecognized");
pub const ARGUMENT_SYNTAX_ERROR: Reply =
    Reply::fixed(501, Some("5.5.4"), "Syntax error in parameters or arguments");
pub const NOT_IMPLEMENTED: Reply = Reply::fixed(502, Some("5.5.1"), "Command not implemented");
pub const BAD_SEQUENCE: Reply = Reply::fixed(503, Some("5.5.1"), "Bad sequence of commands");
pub const PARAMETER_NOT_IMPLEMENTED: Reply = Reply::fixed(504, Some("5.5.4"), "Command parameter not implemented");
pub const LINE_TOO_LONG: Reply = Reply::fixed(500, Some("5.5.2"), "Line too long");
pub const BARE_LINE_ENDING: Reply =
    Reply::fixed(500, Some("5.5.2"), "Bare CR or LF not allowed, closing connection");
pub const TOO_MANY_ERRORS: Reply = Reply::fixed(421, Some("4.7.0"), "Too many errors, closing connection");
pub const TIMEOUT: Reply = Reply::fixed(421, Some("4.4.2"), "Timeout, closing connection");
pub const SHUTTING_DOWN: Reply = Reply::fixed(421, Some("4.3.2"), "Service shutting down, closing connection");
pub const TLS_REQUIRED: Reply = Reply::fixed(530, Some("5.7.0"), "Must issue a STARTTLS command first");
pub const AUTH_REQUIRED: Reply = Reply::fixed(530, Some("5.7.0"), "Authentication required");
pub const AUTH_FAILED: Reply = Reply::fixed(535, Some("5.7.8"), "Authentication credentials invalid");
pub const AUTH_NEEDS_TLS: Reply =
    Reply::fixed(538, Some("5.7.11"), "Encryption required for requested authentication mechanism");
pub const TLS_NOT_AVAILABLE: Reply = Reply::fixed(454, Some("4.7.0"), "TLS not available due to temporary reason");
pub const TOO_MANY_RECIPIENTS: Reply = Reply::fixed(452, Some("4.5.3"), "Too many recipients");
pub const MESSAGE_TOO_LARGE: Reply = Reply::fixed(552, Some("5.3.4"), "Message size exceeds fixed limit");
pub const INSUFFICIENT_STORAGE: Reply = Reply::fixed(452, Some("4.3.1"), "Insufficient system storage");
pub const LOCAL_ERROR: Reply =
    Reply::fixed(451, Some("4.3.0"), "Requested action aborted: local error in processing");
pub const NO_VALID_RECIPIENTS: Reply = Reply::fixed(554, Some("5.5.1"), "No valid recipients");
pub const VERIFY_DISABLED: Reply =
    Reply::fixed(252, Some("2.5.2"), "Cannot VRFY user, but will accept message and attempt delivery");

pub fn greeting(host_name: &str, product: &str) -> Reply {
    Reply::new(220, None, format!("{host_name} ESMTP {product}"))
}
