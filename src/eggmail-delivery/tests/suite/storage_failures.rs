use std::sync::Arc;

use eggmail_core::LogLevel;
use eggmail_storage::records::MessageEventType;
use eggmail_testkit::RecordedLog;
use tempfile::TempDir;

use crate::rig::{BreakableTable, MINUTE, RECIPIENT, Rig, RigOptions, eventually, open_storage_in};

struct Fragile {
    rig: Rig,
    log: Arc<RecordedLog>,
    directory: TempDir,
}

impl Fragile {
    async fn start() -> Self {
        let directory = tempfile::tempdir().expect("a directory");
        let storage = Some(open_storage_in(directory.path()).await);
        let log = Arc::new(RecordedLog::default());
        let rig = Rig::start(RigOptions { storage, log: log.clone(), ..RigOptions::default() }).await;
        Self { rig, log, directory }
    }

    fn table(&self, file: &str, table: &'static str) -> BreakableTable {
        BreakableTable::of(self.directory.path(), file, table)
    }

    async fn until_logged(&self, level: LogLevel, text: &str) {
        eventually(text, async || self.log.at(level).iter().any(|entry| entry.message.contains(text))).await;
    }
}

#[tokio::test]
async fn mail_that_cannot_be_checked_before_sending_is_held_and_not_sent() {
    let fragile = Fragile::start().await;
    let suppressions = fragile.table("config.db", "suppression");
    suppressions.hide();
    let message_id = fragile.rig.send_to(&[RECIPIENT]).await;
    fragile.until_logged(LogLevel::Error, "failed before sending").await;
    fragile.rig.until_held().await;
    assert!(fragile.rig.remote.messages().is_empty());
    assert!(!fragile.rig.has_event(message_id, MessageEventType::Bounced).await);
    suppressions.restore();
    assert_eq!(fragile.rig.claimable_in(MINUTE).await.len(), 1);
}

#[tokio::test]
async fn a_result_that_could_not_be_stored_is_stored_later_and_the_message_is_not_sent_again() {
    let fragile = Fragile::start().await;
    fragile.rig.remote.message_gate().close();
    let message_id = fragile.rig.send_to(&[RECIPIENT]).await;
    fragile.rig.remote.message_gate().reached().await;
    let queue = fragile.table("queue.db", "delivery_queue");
    queue.hide();
    fragile.rig.remote.message_gate().open();
    fragile.until_logged(LogLevel::Warning, "recording results failed (attempt 1); retrying").await;
    queue.restore();
    fragile.rig.event(message_id, MessageEventType::Delivered).await;
    eventually("the queue is empty", async || fragile.rig.waiting().await == 0).await;
    assert_eq!(fragile.rig.remote.messages().len(), 1);
}
