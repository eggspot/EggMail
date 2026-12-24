use std::sync::Arc;

use eggmail_core::Clock;
use eggmail_policy::{LimitSet, SendingCounterSync, SendingDecision, SendingLimits, SendingLimitsOptions};
use eggmail_storage::records::{CounterScope, CounterWindow, SendingCounter};
use eggmail_storage::{Storage, StorageEnvironment, StorageOptions};
use eggmail_testkit::ManualClock;
use uuid::Uuid;

use crate::support::{DAY, HOUR, NOW, TENANT, clock};

struct Server {
    limits: Arc<SendingLimits>,
    sync: SendingCounterSync,
}

impl Server {
    fn start(clock: &Arc<ManualClock>, per_hour: i64, per_day: i64) -> Self {
        let clock: Arc<dyn Clock> = clock.clone();
        let tenant = LimitSet { per_hour: Some(per_hour), per_day: Some(per_day) };
        let limits = SendingLimits::new(Arc::clone(&clock), SendingLimitsOptions { tenant, ..Default::default() });
        let sync = SendingCounterSync::new(Arc::clone(&limits), clock);
        Self { limits, sync }
    }

    fn send(&self, messages: usize) -> SendingDecision {
        self.limits.reserve(TENANT, None, messages)
    }

    fn used(&self, window: CounterWindow) -> i64 {
        let usage = self.limits.usage(TENANT, None);
        let of_tenant = usage.iter().find(|usage| usage.scope == CounterScope::Tenant && usage.window == window);
        of_tenant.expect("counted").used
    }

    async fn flush(&self, storage: &Storage) -> usize {
        self.sync.flush(&storage.config).await.expect("stored")
    }

    async fn load(&self, storage: &Storage) {
        self.sync.load(&storage.config).await.expect("loaded");
    }
}

async fn storage(clock: &Arc<ManualClock>) -> Storage {
    let environment = StorageEnvironment { clock: clock.clone(), ..StorageEnvironment::default() };
    Storage::open_in_memory(StorageOptions::default(), environment).await.expect("storage opens")
}

async fn stored(storage: &Storage) -> Vec<SendingCounter> {
    storage.config.sending_counters(0, 0).await.expect("readable")
}

fn of_tenant(window: CounterWindow, count: i64) -> SendingCounter {
    let seconds = match window {
        CounterWindow::Hour => 3_600,
        CounterWindow::Day => 86_400,
    };
    SendingCounter {
        scope: CounterScope::Tenant,
        tenant_id: TENANT,
        domain: String::new(),
        window,
        window_index: NOW.unix_timestamp() / seconds,
        count,
    }
}

#[tokio::test]
async fn a_restart_does_not_reset_the_current_hour_and_day() {
    let clock = clock();
    let storage = storage(&clock).await;
    let before = Server::start(&clock, 3, 5);
    assert!(before.send(3).is_allowed());
    assert_eq!(before.flush(&storage).await, 4);

    let after = Server::start(&clock, 3, 5);
    after.load(&storage).await;
    assert_eq!((after.used(CounterWindow::Hour), after.used(CounterWindow::Day)), (3, 3));
    assert!(matches!(after.send(1), SendingDecision::Deferred { limit, .. } if limit.window == CounterWindow::Hour));
    clock.advance(HOUR);
    assert!(after.send(2).is_allowed());
    assert!(matches!(after.send(1), SendingDecision::Deferred { limit, .. } if limit.window == CounterWindow::Day));
}

#[tokio::test]
async fn only_changes_are_written_so_nothing_counts_twice() {
    let clock = clock();
    let storage = storage(&clock).await;
    let server = Server::start(&clock, 100, 100);
    server.limits.reserve(TENANT, Some("example.com"), 4);
    assert_eq!(server.flush(&storage).await, 6);
    assert_eq!(server.flush(&storage).await, 0);
    server.limits.reserve(TENANT, Some("example.com"), 2);
    server.flush(&storage).await;
    server.flush(&storage).await;
    let stored = stored(&storage).await;
    assert_eq!(stored.len(), 6);
    assert!(stored.iter().all(|counter| counter.count == 6), "{stored:?}");
    assert_eq!(server.used(CounterWindow::Hour), 6);
}

#[tokio::test]
async fn a_released_reservation_is_taken_off_the_stored_count() {
    let clock = clock();
    let storage = storage(&clock).await;
    let server = Server::start(&clock, 100, 100);
    server.send(3);
    server.flush(&storage).await;
    server.limits.release(TENANT, None, 2, NOW);
    server.flush(&storage).await;
    let restarted = Server::start(&clock, 100, 100);
    restarted.load(&storage).await;
    assert_eq!(restarted.used(CounterWindow::Hour), 1);
}

#[tokio::test]
async fn servers_on_one_database_learn_what_the_others_sent() {
    let clock = clock();
    let storage = storage(&clock).await;
    let (a, b) = (Server::start(&clock, 10, 100), Server::start(&clock, 10, 100));
    let used = || (a.used(CounterWindow::Hour), b.used(CounterWindow::Hour));
    a.send(4);
    b.send(3);
    a.flush(&storage).await;
    b.flush(&storage).await;
    assert_eq!(used(), (4, 7));
    a.flush(&storage).await;
    assert_eq!(used(), (7, 7));
    b.send(2);
    a.flush(&storage).await;
    assert_eq!(used(), (7, 9));
    b.flush(&storage).await;
    a.flush(&storage).await;
    assert_eq!(used(), (9, 9));
    assert!(a.send(1).is_allowed());
    assert!(!a.send(1).is_allowed());
}

#[tokio::test]
async fn a_count_another_server_gave_back_is_taken_off_again() {
    let clock = clock();
    let storage = storage(&clock).await;
    let server = Server::start(&clock, 100, 100);
    let post = async |count| {
        let changes = [of_tenant(CounterWindow::Hour, count), of_tenant(CounterWindow::Day, count)];
        storage.config.add_sending_counters(&changes, 0, 0).await.expect("stored");
    };
    post(3).await;
    server.send(1);
    server.flush(&storage).await;
    assert_eq!(server.used(CounterWindow::Hour), 4);
    post(-3).await;
    server.flush(&storage).await;
    assert_eq!((server.used(CounterWindow::Hour), server.used(CounterWindow::Day)), (1, 1));
    server.send(1);
    server.flush(&storage).await;
    assert!(stored(&storage).await.contains(&of_tenant(CounterWindow::Hour, 2)));
}

#[tokio::test]
async fn a_failed_flush_keeps_its_changes_for_the_next_one() {
    let clock = clock();
    let (closed, open) = (storage(&clock).await, storage(&clock).await);
    closed.close().await;
    let server = Server::start(&clock, 100, 100);
    server.send(5);
    assert!(server.sync.flush(&closed.config).await.is_err());
    assert_eq!(server.flush(&open).await, 4);
    assert!(stored(&open).await.contains(&of_tenant(CounterWindow::Hour, 5)));
    assert!(stored(&open).await.iter().all(|counter| counter.tenant_id == TENANT || counter.tenant_id == Uuid::nil()));
}

#[tokio::test]
async fn windows_long_past_are_removed_from_the_database() {
    let clock = clock();
    let storage = storage(&clock).await;
    let server = Server::start(&clock, 100, 100);
    server.send(1);
    server.flush(&storage).await;
    assert_eq!(stored(&storage).await.len(), 4);
    clock.advance(3 * DAY);
    server.flush(&storage).await;
    assert!(stored(&storage).await.is_empty());
}
