use std::path::Path;
use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::{EmailAddress, ids};
use eggmail_storage::options::{SqliteSyncMode, StorageBackend, StorageOptions};
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, MessageSource,
};
use eggmail_storage::{Storage, StorageEnvironment};
use time::{Duration, OffsetDateTime};
use tokio::task::JoinSet;
use uuid::{Uuid, uuid};

use crate::Result;

const TENANT: Uuid = uuid!("a0000000-0000-7000-8000-000000000001");

pub(super) async fn open_sqlite(directory: &Path, sync_mode: SqliteSyncMode) -> Result<Arc<Storage>> {
    let mut options = StorageOptions::default();
    options.sqlite.data_directory = directory.to_path_buf();
    options.sqlite.sync_mode = sync_mode;
    Ok(Arc::new(Storage::open(options, StorageEnvironment::default()).await?))
}

pub(super) async fn open_postgres(connection_string: &str, connections: usize) -> Result<Arc<Storage>> {
    let mut options = StorageOptions { backend: StorageBackend::Postgres, ..StorageOptions::default() };
    options.postgres.runtime_connection_string = Some(connection_string.to_owned());
    options.postgres.max_pool_size = connections;
    Ok(Arc::new(Storage::open(options, StorageEnvironment::default()).await?))
}

fn message_of(raw: Bytes) -> AcceptedMessage {
    let address = |text| EmailAddress::parse(text, false).expect("an address");
    let now = OffsetDateTime::now_utc();
    AcceptedMessage {
        message_id: ids::new_id(),
        tenant_id: TENANT,
        source: MessageSource::Smtp,
        envelope_from: address("sender@bench.test"),
        recipients: vec![AcceptedRecipient { delivery_id: ids::new_id(), address: address("rcpt@dest.test") }],
        raw,
        received_at: now,
        expires_at: now + Duration::days(5),
        idempotency: None,
        remote_address: None,
        authenticated: None,
        headers_utf8: false,
        content: None,
        retain_raw: false,
        sending_domain: None,
        sending_domain_id: None,
        message_id_header: None,
        tags: Vec::new(),
    }
}

pub(super) async fn accept_all(storage: &Arc<Storage>, raw: &Bytes, messages: usize, writers: usize) {
    let mut tasks = JoinSet::new();
    for writer in 0..writers {
        let (storage, raw) = (Arc::clone(storage), raw.clone());
        tasks.spawn(async move {
            for _ in (writer..messages).step_by(writers) {
                storage.queue.accept(message_of(raw.clone())).await.expect("the message is stored");
            }
        });
    }

    finish(tasks).await;
}

pub(super) async fn record_all(storage: &Arc<Storage>, deliveries: &[ClaimedDelivery], writers: usize) {
    let mut tasks = JoinSet::new();
    for share in deliveries.chunks(deliveries.len().div_ceil(writers).max(1)) {
        let storage = Arc::clone(storage);
        let deliveries: Vec<Uuid> = share.iter().map(|delivery| delivery.delivery_id).collect();
        tasks.spawn(async move {
            for delivery in deliveries {
                storage.queue.record_attempt(delivered(delivery)).await.expect("the result is stored");
            }
        });
    }

    finish(tasks).await;
}

fn delivered(delivery: Uuid) -> DeliveryAttempt {
    DeliveryAttempt {
        smtp_code: Some(250),
        enhanced_code: Some("2.0.0".to_owned()),
        message: Some("OK".to_owned()),
        mx_host: Some("mx.dest.test".to_owned()),
        ..DeliveryAttempt::new(delivery, DeliveryOutcome::Delivered, OffsetDateTime::now_utc())
    }
}

pub(super) async fn finish(mut tasks: JoinSet<()>) {
    while let Some(ended) = tasks.join_next().await {
        ended.expect("the writer finishes");
    }
}
