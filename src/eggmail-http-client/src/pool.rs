use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use crate::connection::Connection;
use crate::target::Target;

pub(crate) struct Pool {
    idle: Mutex<HashMap<Target, Vec<IdleConnection>>>,
    idle_timeout: Duration,
    max_age: Duration,
    max_idle_per_target: usize,
}

struct IdleConnection {
    connection: Connection,
    since: Instant,
}

impl Pool {
    pub(crate) fn new(idle_timeout: Duration, max_age: Duration, max_idle_per_target: usize) -> Self {
        Self { idle: Mutex::default(), idle_timeout, max_age, max_idle_per_target }
    }

    pub(crate) fn take(&self, target: &Target) -> Option<Connection> {
        let mut idle = self.lock();
        let connections = idle.get_mut(target)?;
        let usable = std::iter::from_fn(|| connections.pop()).find(|idle| self.is_usable(idle));
        if connections.is_empty() {
            idle.remove(target);
        }

        usable.map(|idle| idle.connection)
    }

    pub(crate) fn keep(&self, target: Target, connection: Connection) {
        let returned = IdleConnection { connection, since: Instant::now() };
        if !self.is_usable(&returned) {
            return;
        }

        let mut idle = self.lock();
        let connections = idle.entry(target).or_default();
        if connections.len() < self.max_idle_per_target {
            connections.push(returned);
        }
    }

    pub(crate) fn close_expired(&self) {
        self.lock().retain(|_, connections| {
            connections.retain(|idle| self.is_usable(idle));
            !connections.is_empty()
        });
    }

    fn is_usable(&self, idle: &IdleConnection) -> bool {
        !idle.connection.is_closed()
            && idle.since.elapsed() < self.idle_timeout
            && idle.connection.opened_at().elapsed() < self.max_age
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Target, Vec<IdleConnection>>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
