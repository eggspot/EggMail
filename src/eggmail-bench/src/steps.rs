mod authentication;
mod delivery;
mod dkim;
mod dns;
mod mailboxes;
mod mime;
mod policy;
mod queue;
mod storage;
mod submission;
mod tls;
mod tokens;

use crate::Result;
use crate::measure::Bench;

pub(crate) const SMALL_MESSAGE_HEAD: &str = "From: Tester <news@bench.test>\r\nTo: rcpt0@dest.test\r\n\
    Subject: load test\r\nDate: Mon, 12 Oct 2026 08:00:00 +0000\r\nMessage-ID: <abcdef@bench.test>\r\n\
    MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n";
pub(crate) const RECEIVED: &str = "Received: from client.test (127.0.0.1) by egg.local with ESMTPSA id abc; \
    Mon, 12 Oct 2026 08:00:00 +0000\r\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Protocol,
    Submission,
    Delivery,
    Storage,
    Mailboxes,
}

impl Group {
    pub const ALL: [Self; 5] =
        [Self::Protocol, Self::Submission, Self::Delivery, Self::Storage, Self::Mailboxes];

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|group| group.name() == name.trim())
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Protocol => "protocol",
            Self::Submission => "submission",
            Self::Delivery => "delivery",
            Self::Storage => "storage",
            Self::Mailboxes => "mailboxes",
        }
    }
}

pub async fn run(bench: &mut Bench, groups: &[Group]) -> Result<()> {
    for group in groups {
        match group {
            Group::Protocol => {
                mime::run(bench).await?;
                authentication::run(bench).await?;
                dkim::run(bench).await?;
                dns::run(bench).await?;
                tokens::run(bench).await?;
                policy::run(bench).await?;
                tls::run(bench).await?;
            }
            Group::Submission => submission::run(bench).await?,
            Group::Delivery => delivery::run(bench).await?,
            Group::Storage => storage::run(bench).await?,
            Group::Mailboxes => mailboxes::run(bench).await?,
        }
    }

    Ok(())
}

pub(crate) fn message_of_two_kilobytes() -> Vec<u8> {
    format!("{SMALL_MESSAGE_HEAD}{}\r\n", "x".repeat(1800)).into_bytes()
}

pub(crate) fn tiny_message() -> Vec<u8> {
    format!("{SMALL_MESSAGE_HEAD}hello\r\n").into_bytes()
}
