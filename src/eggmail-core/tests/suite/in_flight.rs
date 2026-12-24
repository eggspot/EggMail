use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eggmail_core::InFlight;
use tokio::sync::Semaphore;

#[tokio::test]
async fn work_for_one_key_runs_once_at_a_time() {
    let in_flight = InFlight::<&str, usize>::default();
    let (started, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(Semaphore::new(0)));
    let ask = |key| {
        let (started, gate) = (Arc::clone(&started), Arc::clone(&gate));
        in_flight.join_or_start(key, move || {
            Box::pin(async move {
                let number = started.fetch_add(1, Ordering::SeqCst) + 1;
                gate.acquire().await.expect("an open semaphore").forget();
                number
            })
        })
    };
    let open = async {
        tokio::task::yield_now().await;
        gate.add_permits(3);
    };
    let (a, b, other, ()) = tokio::join!(ask("a"), ask("a"), ask("b"), open);
    assert_eq!(a, b);
    assert_ne!(a, other);
    assert_eq!(started.load(Ordering::SeqCst), 2);
    assert_eq!(ask("a").await, Some(3));
}

#[tokio::test]
async fn work_that_panics_frees_its_key() {
    let in_flight = InFlight::<u8, u8>::default();
    let failed = in_flight.join_or_start(1, || Box::pin(async { panic!("on purpose") })).await;
    assert_eq!(failed, None);
    assert_eq!(in_flight.join_or_start(1, || Box::pin(async { 7 })).await, Some(7));
}
