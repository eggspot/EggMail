use std::sync::{Arc, OnceLock};

use bytes::Bytes;
use eggmail_core::EmailAddress;
use eggmail_dkim::{DkimError, DkimSigner};
use eggmail_mime::downgrade::{EightBitDowngrade, downgrade_eight_bit};
use eggmail_mime::{MimeLimits, inspection};
use eggmail_smtp_client::Envelope;
use eggmail_smtp_protocol::{Capabilities, Reply};

#[cfg(test)]
mod tests;

const UTF8_HEADERS_REFUSED: Reply = Reply::fixed(
    554,
    Some("5.6.9"),
    "the message has internationalized (UTF-8) header fields and the receiving server does not support SMTPUTF8 \
    (RFC 6531); it cannot be delivered there",
);
const UTF8_SENDER_REFUSED: Reply = Reply::fixed(
    553,
    Some("5.6.7"),
    "the sender address is internationalized and the receiving server does not support SMTPUTF8 (RFC 6531)",
);
const UTF8_RECIPIENT_REFUSED: Reply = Reply::fixed(
    553,
    Some("5.6.7"),
    "the recipient address is internationalized and the receiving server does not support SMTPUTF8 (RFC 6531)",
);
const FORWARD_NOT_CONVERTED: Reply = Reply::fixed(
    554,
    Some("5.6.1"),
    "the receiving server does not support 8BITMIME and the message is forwarded unchanged (converting it to 7-bit \
    would break its signatures); it cannot be delivered there",
);

pub(crate) enum Fit {
    Sendable(Transmittable),
    Refused(Reply),
}

pub(crate) struct Transmittable {
    pub(crate) envelope: Envelope,
    pub(crate) message: Bytes,
    pub(crate) refused_recipients: Vec<(EmailAddress, Reply)>,
}

enum SevenBit {
    Converted(Bytes),
    Impossible(Reply),
}

pub(crate) struct OutgoingMessage {
    raw: Bytes,
    signer: Option<Arc<DkimSigner>>,
    sender: EmailAddress,
    is_byte_exact: bool,
    has_utf8_headers: bool,
    has_eight_bit_body: bool,
    as_stored: OnceLock<Bytes>,
    seven_bit: OnceLock<SevenBit>,
}

pub(crate) struct OutgoingMessageParts {
    pub(crate) raw: Bytes,
    pub(crate) signer: Option<Arc<DkimSigner>>,
    pub(crate) sender: EmailAddress,
    pub(crate) is_byte_exact: bool,
    pub(crate) has_utf8_headers: bool,
}

impl OutgoingMessage {
    pub(crate) fn new(parts: OutgoingMessageParts) -> Self {
        let OutgoingMessageParts { raw, signer, sender, is_byte_exact, has_utf8_headers } = parts;
        Self {
            has_utf8_headers: has_utf8_headers || inspection::has_valid_utf8_headers(&raw),
            has_eight_bit_body: inspection::has_eight_bit_body(&raw),
            raw,
            signer,
            sender,
            is_byte_exact,
            as_stored: OnceLock::new(),
            seven_bit: OnceLock::new(),
        }
    }

    pub(crate) fn fit_to(&self, server: &Capabilities, recipients: &[EmailAddress]) -> Result<Fit, DkimError> {
        if self.has_utf8_headers && !server.smtp_utf8 {
            return Ok(Fit::Refused(UTF8_HEADERS_REFUSED));
        }

        if self.sender.requires_smtp_utf8() && !server.smtp_utf8 {
            return Ok(Fit::Refused(UTF8_SENDER_REFUSED));
        }

        let is_takeable = |recipient: &EmailAddress| server.smtp_utf8 || !recipient.requires_smtp_utf8();
        let (accepted, refused): (Vec<_>, Vec<_>) = recipients.iter().cloned().partition(is_takeable);
        if accepted.is_empty() {
            return Ok(Fit::Refused(UTF8_RECIPIENT_REFUSED));
        }

        let message = if self.has_eight_bit_body && !server.eight_bit_mime {
            if self.is_byte_exact {
                return Ok(Fit::Refused(FORWARD_NOT_CONVERTED));
            }

            match self.as_seven_bit()? {
                SevenBit::Converted(message) => message.clone(),
                SevenBit::Impossible(reply) => return Ok(Fit::Refused(reply.clone())),
            }
        } else {
            self.as_stored()?
        };
        let needs_smtp_utf8 = self.has_utf8_headers
            || self.sender.requires_smtp_utf8()
            || accepted.iter().any(EmailAddress::requires_smtp_utf8);
        Ok(Fit::Sendable(Transmittable {
            envelope: Envelope {
                sender: self.sender.clone(),
                recipients: accepted,
                needs_smtp_utf8,
                has_eight_bit_content: self.has_eight_bit_body && server.eight_bit_mime,
            },
            message,
            refused_recipients: refused.into_iter().map(|recipient| (recipient, UTF8_RECIPIENT_REFUSED)).collect(),
        }))
    }

    fn as_stored(&self) -> Result<Bytes, DkimError> {
        if let Some(message) = self.as_stored.get() {
            return Ok(message.clone());
        }

        let message = self.signed(&self.raw)?.unwrap_or_else(|| self.raw.clone());
        Ok(self.as_stored.get_or_init(|| message).clone())
    }

    fn as_seven_bit(&self) -> Result<&SevenBit, DkimError> {
        if let Some(known) = self.seven_bit.get() {
            return Ok(known);
        }

        let seven_bit = match downgrade_eight_bit(&self.raw, &MimeLimits::default()) {
            EightBitDowngrade::NotNeeded => SevenBit::Converted(self.as_stored()?),
            EightBitDowngrade::Downgraded(message) => {
                SevenBit::Converted(self.signed(&message)?.unwrap_or_else(|| Bytes::from(message)))
            }
            EightBitDowngrade::Impossible(reason) => {
                let text = format!(
                    "the receiving server does not support 8BITMIME and the message cannot be converted to 7-bit: \
                    {reason}"
                );
                SevenBit::Impossible(Reply::new(554, Some("5.6.1"), text))
            }
        };
        Ok(self.seven_bit.get_or_init(|| seven_bit))
    }

    fn signed(&self, message: &[u8]) -> Result<Option<Bytes>, DkimError> {
        let Some(signer) = &self.signer else {
            return Ok(None);
        };
        let signature = signer.signature_of(message)?;
        Ok(Some([&signature, message].concat().into()))
    }
}
