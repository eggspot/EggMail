use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use eggmail_core::futures::join_all;
use eggmail_core::{BoxFuture, Clock};
use eggmail_tls::TrustStore;

use crate::connection::SmtpConnection;
use crate::error::ClientError;
use crate::metrics;
use crate::options::{ClientOptions, PoolLimits};
use crate::target::{PoolKey, Target};

pub struct ConnectionPool {
    options: Arc<ClientOptions>,
    limits: PoolLimits,
    trust: TrustStore,
    clock: Arc<dyn Clock>,
    idle: Mutex<Idle>,
}

#[derive(Default)]
struct Idle {
    connections: HashMap<PoolKey, Vec<SmtpConnection>>,
    count: usize,
    is_closed: bool,
}

impl ConnectionPool {
    pub fn start(options: ClientOptions, limits: PoolLimits, trust: TrustStore, clock: Arc<dyn Clock>) -> Arc<Self> {
        let pool = Arc::new(Self { options: Arc::new(options), limits, trust, clock, idle: Mutex::default() });
        tokio::spawn(close_expired_regularly(Arc::downgrade(&pool), limits.idle_timeout));
        pool
    }

    pub fn idle_connections(&self) -> usize {
        self.lock().count
    }

    pub async fn rent(&self, target: &Target) -> Result<SmtpConnection, ClientError> {
        let key = target.pool_key();
        while let Some(mut connection) = self.take_idle(&key) {
            if connection.idle_time() < self.limits.idle_timeout && connection.is_alive().await {
                metrics::POOL_HITS.add(1);
                return Ok(connection);
            }
        }

        SmtpConnection::connect(target.clone(), Arc::clone(&self.options), &self.trust, Arc::clone(&self.clock)).await
    }

    pub async fn give_back(&self, mut connection: SmtpConnection) {
        let key = connection.target().pool_key();
        let is_worn_out = connection.message_count() >= self.limits.max_messages_per_connection;
        if is_worn_out || !self.lock().has_room(&key, &self.limits) {
            connection.quit().await;
            return;
        }

        let is_ready = connection.is_reusable() && connection.reset().await.is_ok() && connection.is_reusable();
        if is_ready && let Some(surplus) = self.keep(key, connection) {
            surplus.quit().await;
        }
    }

    pub async fn close(&self) {
        let connections = {
            let mut idle = self.lock();
            idle.is_closed = true;
            idle.take_all(|_| true)
        };
        quit_all(connections).await;
    }

    async fn close_expired(&self) {
        let expired = self.lock().take_all(|connection| connection.idle_time() >= self.limits.idle_timeout);
        quit_all(expired).await;
    }

    fn take_idle(&self, key: &PoolKey) -> Option<SmtpConnection> {
        let mut idle = self.lock();
        let connection = idle.connections.get_mut(key)?.pop()?;
        idle.count -= 1;
        Some(connection)
    }

    fn keep(&self, key: PoolKey, connection: SmtpConnection) -> Option<SmtpConnection> {
        let mut idle = self.lock();
        if !idle.has_room(&key, &self.limits) {
            return Some(connection);
        }

        idle.connections.entry(key).or_default().push(connection);
        idle.count += 1;
        None
    }

    fn lock(&self) -> MutexGuard<'_, Idle> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Idle {
    fn has_room(&self, key: &PoolKey, limits: &PoolLimits) -> bool {
        let count_for_target = self.connections.get(key).map_or(0, Vec::len);
        !self.is_closed && self.count < limits.max_idle && count_for_target < limits.max_idle_per_target
    }

    fn take_all(&mut self, is_wanted: impl Fn(&SmtpConnection) -> bool) -> Vec<SmtpConnection> {
        let mut taken = Vec::new();
        self.connections.retain(|_, connections| {
            taken.extend(connections.extract_if(.., |connection| is_wanted(connection)));
            !connections.is_empty()
        });
        self.count -= taken.len();
        taken
    }
}

async fn quit_all(connections: Vec<SmtpConnection>) {
    join_all(connections.into_iter().map(|connection| Box::pin(connection.quit()) as BoxFuture<'_, ()>)).await;
}

async fn close_expired_regularly(pool: Weak<ConnectionPool>, interval: Duration) {
    loop {
        tokio::time::sleep(interval).await;
        let Some(pool) = pool.upgrade() else {
            return;
        };
        pool.close_expired().await;
    }
}
