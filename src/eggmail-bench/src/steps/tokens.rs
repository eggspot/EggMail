use std::sync::Arc;
use std::time::Duration;

use eggmail_dsn::sender_rewriting::DEFAULT_MAX_AGE_DAYS;
use eggmail_dsn::{BounceTokens, ForwardHopMarker, KeyRing, SenderRewriter};
use time::macros::datetime;
use uuid::uuid;

use crate::Result;
use crate::measure::Bench;

const TWO_WEEKS: Duration = Duration::from_secs(14 * 24 * 60 * 60);

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let keys = [1, 2, 3].map(|id| (id, KeyRing::generate_key()));
    let ring = Arc::new(KeyRing::new(&keys, 3)?);
    let now = datetime!(2026-10-23 12:00 UTC);
    let tenant = uuid!("a0000000-0000-7000-8000-000000000001");
    let domain = uuid!("d0000000-0000-7000-8000-000000000001");

    let bounces = BounceTokens::new(Arc::clone(&ring));
    let token = bounces.local_part(tenant, domain, now, Some("example.net"));
    assert!(bounces.decode(&token, now, TWO_WEEKS).is_some());
    bench
        .measure("tokens: make a bounce address", async || {
            bounces.local_part(tenant, domain, now, Some("example.net"))
        })
        .await;
    bench
        .measure("tokens: check a bounce address", async || {
            bounces.decode(&token, now, TWO_WEEKS)
        })
        .await;

    let rewriter = SenderRewriter::new(Arc::clone(&ring), DEFAULT_MAX_AGE_DAYS)?;
    let rewritten = rewriter.local_part("sender.example", "alice", now);
    assert!(rewriter.verify(&rewritten, now));
    bench
        .measure("tokens: rewrite a sender", async || {
            rewriter.local_part("sender.example", "alice", now)
        })
        .await;
    bench.measure("tokens: check a rewritten sender", async || rewriter.verify(&rewritten, now)).await;

    let marker = ForwardHopMarker::new(ring);
    let hash = ForwardHopMarker::body_hash(b"Hello\r\n");
    let value = marker.value(1, &hash);
    assert_eq!(marker.verify(&value, &hash), Some(1));
    bench.measure("tokens: check a forward marker", async || marker.verify(&value, &hash)).await;
    Ok(())
}
