use std::net::IpAddr;

use eggmail_core::EmailAddress;

use super::addresses::{AddressKind, BounceAddresses};
use super::processor::BounceProcessor;
use crate::error::Result;

const MAX_REPORT_BYTES: usize = 256 * 1024;

pub struct BounceMailbox {
    pub addresses: BounceAddresses,
    pub processor: BounceProcessor,
}

impl BounceMailbox {
    pub async fn receive(&self, recipients: &[EmailAddress], message: &[u8], client: IpAddr) -> Result<()> {
        let report = &message[..message.len().min(MAX_REPORT_BYTES)];
        for recipient in recipients {
            if self.addresses.has_valid_token(recipient.local_part())
                && self.addresses.classify(recipient, client).await? == AddressKind::Bounce
            {
                self.processor.process(recipient.local_part(), report).await?;
            }
        }

        Ok(())
    }
}
