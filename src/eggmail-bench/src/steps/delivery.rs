use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{BoxFuture, SystemClock, futures};
use eggmail_dkim::{DkimSigner, SignerOptions, SigningKey};
use eggmail_storage::Storage;
use eggmail_storage::options::SqliteSyncMode;
use eggmail_storage::records::ClaimedDelivery;
use time::OffsetDateTime;

use crate::Result;
use crate::customer::DOMAIN;
use crate::measure::Bench;
use crate::steps::queue::{open_sqlite, record_all};
use crate::steps::submission::Submissions;
use crate::steps::{RECEIVED, message_of_two_kilobytes};

const MESSAGES: usize = 4096;
const CLAIMED_AT_ONCE: usize = 64;
const AT_ONCE: usize = 32;
const LEASE: Duration = Duration::from_secs(600);

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let message = message_of_two_kilobytes();
    measure_signing(bench, &message).await?;
    let directory = tempfile::tempdir()?;
    let storage = open_sqlite(directory.path(), SqliteSyncMode::Off).await?;
    let submissions = Submissions::to(&storage, message).await?;
    for _ in 0..MESSAGES / AT_ONCE {
        submissions.submit_together(AT_ONCE).await;
    }

    let mut deliveries = Vec::with_capacity(MESSAGES);
    let name = format!("delivery: claim in batches of {CLAIMED_AT_ONCE}");
    bench.measure_once(&name, MESSAGES, async || deliveries = claim_everything(&storage).await).await;
    assert_eq!(deliveries.len(), MESSAGES, "every delivery is claimed");
    measure_reading(bench, &storage, &deliveries).await;
    let (one_by_one, together) = deliveries.split_at(MESSAGES / 2);
    bench
        .measure_once("delivery: record a result", one_by_one.len(), async || {
            record_all(&storage, one_by_one, 1).await;
        })
        .await;
    let name = format!("delivery: record a result, {AT_ONCE} at once");
    bench.measure_once(&name, together.len(), async || record_all(&storage, together, AT_ONCE).await).await;
    storage.close().await;
    Ok(())
}

async fn measure_signing(bench: &mut Bench, message: &[u8]) -> Result<()> {
    let options = SignerOptions::new(DOMAIN, "bench1");
    let signer = DkimSigner::new(options, SigningKey::generate()?, Arc::new(SystemClock))?;
    let relayed = [RECEIVED.as_bytes(), message].concat();
    bench.measure("delivery: sign with DKIM", async || signer.signature_of(&relayed).expect("a signature")).await;
    Ok(())
}

async fn claim_everything(storage: &Storage) -> Vec<ClaimedDelivery> {
    let mut deliveries = Vec::with_capacity(MESSAGES);
    loop {
        let now = OffsetDateTime::now_utc();
        let claimed = storage.queue.claim("bench", CLAIMED_AT_ONCE, now, LEASE).await;
        let claimed = claimed.expect("the queue is readable");
        if claimed.is_empty() {
            return deliveries;
        }

        deliveries.extend(claimed);
    }
}

async fn measure_reading(bench: &mut Bench, storage: &Storage, deliveries: &[ClaimedDelivery]) {
    let is_suppressed = async |delivery: &ClaimedDelivery| {
        let recipient = delivery.recipient.to_string();
        storage.config.is_suppressed(delivery.tenant_id, &recipient).await.expect("the list is readable")
    };
    let raw = async |delivery: &ClaimedDelivery| {
        storage.queue.raw(delivery.message_id).await.expect("the spool is readable").expect("a message")
    };
    let mut next = deliveries.iter().cycle();
    let mut next_delivery = move || next.next().expect("there are deliveries");
    bench.measure("delivery: look for a suppression", async || is_suppressed(next_delivery()).await).await;
    let mut next = deliveries.iter().cycle();
    let mut next_delivery = move || next.next().expect("there are deliveries");
    bench.measure("delivery: read the message", async || raw(next_delivery()).await).await;
    let mut batches = deliveries.as_chunks::<AT_ONCE>().0.iter().cycle();
    let name = format!("delivery: read the message, {AT_ONCE} at once");
    bench
        .measure_batches(&name, AT_ONCE, async || {
            let batch = batches.next().expect("there are deliveries").iter();
            futures::join_all(batch.map(|delivery| Box::pin(raw(delivery)) as BoxFuture<'_, _>)).await
        })
        .await;
}
