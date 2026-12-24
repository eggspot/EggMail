use std::time::Duration;

use eggmail_core::ids;

use super::Waiters;

const AT_ONCE: Duration = Duration::ZERO;
const A_WHILE: Duration = Duration::from_secs(30);

#[tokio::test]
async fn a_wake_before_the_wait_is_not_lost() {
    let waiters = Waiters::default();
    let (link, other) = (ids::new_id(), ids::new_id());
    let turn = waiters.take_turn(link);
    waiters.wake(other);
    assert!(!turn.woken_within(AT_ONCE).await);
    waiters.wake(link);
    assert!(turn.woken_within(A_WHILE).await);
    assert!(!turn.is_over());
}

#[tokio::test]
async fn a_newer_request_of_the_same_server_ends_the_older_one() {
    let waiters = Waiters::default();
    let link = ids::new_id();
    let older = waiters.take_turn(link);
    let newer = waiters.take_turn(link);
    assert!(older.woken_within(A_WHILE).await);
    assert!(older.is_over() && !newer.is_over());

    drop(older);
    waiters.wake(link);
    assert!(newer.woken_within(A_WHILE).await);
}

#[tokio::test]
async fn an_ended_link_and_a_stopping_server_let_nobody_wait() {
    let waiters = Waiters::default();
    let (ended, open) = (ids::new_id(), ids::new_id());
    let (of_ended, of_open) = (waiters.take_turn(ended), waiters.take_turn(open));
    waiters.end(ended);
    assert!(of_ended.is_over() && !of_open.is_over());

    waiters.close();
    assert!(of_open.is_over() && of_open.woken_within(A_WHILE).await);
    assert!(waiters.take_turn(open).is_over());
}
