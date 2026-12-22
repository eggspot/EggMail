pub const FROM: &str = "From";
pub const SENDER: &str = "Sender";
pub const REPLY_TO: &str = "Reply-To";
pub const TO: &str = "To";
pub const CC: &str = "Cc";
pub const BCC: &str = "Bcc";
pub const SUBJECT: &str = "Subject";
pub const DATE: &str = "Date";
pub const MESSAGE_ID: &str = "Message-ID";
pub const IN_REPLY_TO: &str = "In-Reply-To";
pub const REFERENCES: &str = "References";
pub const RECEIVED: &str = "Received";
pub const RETURN_PATH: &str = "Return-Path";
pub const MIME_VERSION: &str = "MIME-Version";
pub const CONTENT_TYPE: &str = "Content-Type";
pub const CONTENT_TRANSFER_ENCODING: &str = "Content-Transfer-Encoding";
pub const CONTENT_DISPOSITION: &str = "Content-Disposition";
pub const CONTENT_ID: &str = "Content-ID";
pub const CONTENT_DESCRIPTION: &str = "Content-Description";
pub const DKIM_SIGNATURE: &str = "DKIM-Signature";
pub const AUTHENTICATION_RESULTS: &str = "Authentication-Results";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HeaderId {
    Unknown,
    From,
    Sender,
    ReplyTo,
    To,
    Cc,
    Bcc,
    Subject,
    Date,
    MessageId,
    InReplyTo,
    References,
    Received,
    ReturnPath,
    MimeVersion,
    ContentType,
    ContentTransferEncoding,
    ContentDisposition,
    ContentId,
    ContentDescription,
    DkimSignature,
    AuthenticationResults,
    ResentDate,
    ResentFrom,
    ResentSender,
    ResentTo,
    ResentCc,
    ResentBcc,
    ResentMessageId,
}

const KNOWN: [(&str, HeaderId); 28] = [
    (FROM, HeaderId::From),
    (TO, HeaderId::To),
    (SUBJECT, HeaderId::Subject),
    (DATE, HeaderId::Date),
    (MESSAGE_ID, HeaderId::MessageId),
    (RECEIVED, HeaderId::Received),
    (MIME_VERSION, HeaderId::MimeVersion),
    (CONTENT_TYPE, HeaderId::ContentType),
    (CONTENT_TRANSFER_ENCODING, HeaderId::ContentTransferEncoding),
    (DKIM_SIGNATURE, HeaderId::DkimSignature),
    (CC, HeaderId::Cc),
    (BCC, HeaderId::Bcc),
    (SENDER, HeaderId::Sender),
    (REPLY_TO, HeaderId::ReplyTo),
    (IN_REPLY_TO, HeaderId::InReplyTo),
    (REFERENCES, HeaderId::References),
    (RETURN_PATH, HeaderId::ReturnPath),
    (CONTENT_DISPOSITION, HeaderId::ContentDisposition),
    (CONTENT_ID, HeaderId::ContentId),
    (CONTENT_DESCRIPTION, HeaderId::ContentDescription),
    (AUTHENTICATION_RESULTS, HeaderId::AuthenticationResults),
    ("Resent-Date", HeaderId::ResentDate),
    ("Resent-From", HeaderId::ResentFrom),
    ("Resent-Sender", HeaderId::ResentSender),
    ("Resent-To", HeaderId::ResentTo),
    ("Resent-Cc", HeaderId::ResentCc),
    ("Resent-Bcc", HeaderId::ResentBcc),
    ("Resent-Message-ID", HeaderId::ResentMessageId),
];

impl HeaderId {
    pub fn identify(name: &[u8]) -> Self {
        KNOWN
            .iter()
            .find(|(known, _)| known.len() == name.len() && known.as_bytes().eq_ignore_ascii_case(name))
            .map_or(Self::Unknown, |(_, id)| *id)
    }
}
