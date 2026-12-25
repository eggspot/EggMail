use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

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

#[test]
fn work_that_begins_while_the_server_stops_ends_at_once() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let stopped = runtime.handle().clone();
    runtime.shutdown_timeout(Duration::from_secs(30));
    let _context = stopped.enter();
    let in_flight = InFlight::<u8, u8>::default();
    for _ in 0..2 {
        let mut asked = pin!(in_flight.join_or_start(1, || Box::pin(async { 7 })));
        let answer = asked.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        assert_eq!(answer, Poll::Ready(None));
    }
}
