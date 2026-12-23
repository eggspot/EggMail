use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::message_trace::MessageTracer;
use eggmail_core::{BoxFuture, EmailAddress, SystemClock, futures};
use eggmail_policy::{SenderPolicy, SenderPolicyOptions};
use eggmail_server::submission::{Submission, SubmissionOptions, Submitter};
use eggmail_storage::Storage;
use eggmail_storage::options::SqliteSyncMode;
use eggmail_storage::records::{MessageSource, Tenant};

use crate::Result;
use crate::customer::Customer;
use crate::measure::Bench;
use crate::steps::queue::open_sqlite;
use crate::steps::{RECEIVED, message_of_two_kilobytes, tiny_message};

const AT_ONCE: usize = 32;

pub(super) struct Submissions {
    submitter: Submitter,
    tenant: Tenant,
    message: Bytes,
}

impl Submissions {
    pub(super) async fn to(storage: &Arc<Storage>, message: Vec<u8>) -> Result<Self> {
        let policy = SenderPolicy::new(SenderPolicyOptions::default())?;
        let submitter = Submitter::new(
            Arc::clone(storage),
            Arc::new(SystemClock),
            MessageTracer::disabled(),
            Arc::default(),
            Arc::default(),
            SubmissionOptions::new("bench.local", policy),
        );
        let tenant = Customer::create(&storage.config).await?.tenant;
        Ok(Self { submitter, tenant, message: Bytes::from(message) })
    }

    fn with_message(self, message: Vec<u8>) -> Self {
        Self { message: Bytes::from(message), ..self }
    }

    pub(super) async fn submit(&self) {
        let address = |text| EmailAddress::parse(text, false).expect("an address");
        let submission = Submission {
            message_id: None,
            tenant: &self.tenant,
            source: MessageSource::Smtp,
            envelope_from: address("load0@bench.test"),
            recipients: vec![address("rcpt0@dest.test")],
            message: self.message.clone(),
            received_header: RECEIVED.as_bytes(),
            remote_address: Some("127.0.0.1".to_owned()),
            authenticated: Some("bench".to_owned()),
            idempotency: None,
            store_attachments: None,
            tags: Vec::new(),
        };
        let accepted = self.submitter.submit(submission).await.expect("the message is submitted");
        assert!(accepted.is_accepted(), "{accepted:?}");
    }

    pub(super) async fn submit_together(&self, messages: usize) {
        let submissions = (0..messages).map(|_| -> BoxFuture<'_, ()> { Box::pin(self.submit()) });
        futures::join_all(submissions).await;
    }
}

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let directory = tempfile::tempdir()?;
    let storage = open_sqlite(directory.path(), SqliteSyncMode::Off).await?;
    let submissions = Submissions::to(&storage, message_of_two_kilobytes()).await?;
    bench.measure("submission: 2 KB", async || submissions.submit().await).await;
    let name = format!("submission: 2 KB, {AT_ONCE} at once");
    bench.measure_batches(&name, AT_ONCE, async || submissions.submit_together(AT_ONCE).await).await;
    let submissions = submissions.with_message(tiny_message());
    bench.measure("submission: tiny", async || submissions.submit().await).await;
    storage.close().await;
    Ok(())
}
