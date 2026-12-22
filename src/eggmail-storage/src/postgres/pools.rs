use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Object, Pool, PoolError, RecyclingMethod, Runtime};
use eggmail_core::Clock;
use rustls::RootCertStore;

use super::advisory_locks;
use super::connection_string::ConnectionString;
use super::partitions::Partitions;
use super::pressure::{PoolHistory, PoolSample, PostgresPressure};
use super::session::PostgresSession;
use super::tls::PostgresTls;
use crate::engine::{Part, Session, Work, values};
use crate::error::{Result, StorageError, StorageErrorKind};
use crate::metrics;
use crate::options::{PostgresOptions, StorageOptions};

const BEGIN: &str = "BEGIN";
const BEGIN_SNAPSHOT: &str = "BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY";
const OWNER_POOL_SIZE: usize = 4;
const COORDINATION_POOL_SIZE: usize = 2;
const MAX_ATTEMPTS: usize = 3;
const COORDINATION_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct Roles {
    pub(crate) runtime: Option<String>,
    pub(crate) owner: Option<String>,
    pub(crate) read_only: Option<String>,
    pub(crate) is_single: bool,
}

impl Roles {
    pub(crate) fn runtime_to_grant(&self) -> Option<&str> {
        self.runtime.as_deref().filter(|_| !self.is_single)
    }

    pub(crate) fn read_only_to_grant(&self) -> Option<&str> {
        self.read_only
            .as_deref()
            .filter(|role| self.runtime.as_deref() != Some(role) && self.owner.as_deref() != Some(role))
    }
}

struct ConnectionPool {
    label: &'static str,
    pool: Pool,
}

impl ConnectionPool {
    async fn connection(&self) -> Result<Object, PoolError> {
        let result = self.pool.get().await;
        if matches!(result, Err(PoolError::Timeout(_))) {
            metrics::POOL_TIMEOUTS.add_for(&[self.label], 1);
        }

        result
    }

    fn update_gauges(&self) {
        let status = self.pool.status();
        let in_use = status.size.saturating_sub(status.available);
        let measured = |count: usize| i64::try_from(count).unwrap_or(i64::MAX);
        metrics::POOL_CONNECTIONS.set_for(&[self.label, "used"], measured(in_use));
        metrics::POOL_CONNECTIONS.set_for(&[self.label, "idle"], measured(status.available));
        metrics::POOL_MAX_CONNECTIONS.set_for(&[self.label], measured(status.max_size));
        metrics::POOL_WAITING.set_for(&[self.label], measured(status.waiting));
    }
}

pub(crate) struct PostgresPools {
    pub(crate) options: PostgresOptions,
    pub(crate) roles: Roles,
    pub(crate) partitions: Partitions,
    runtime: ConnectionPool,
    owner: ConnectionPool,
    coordination: ConnectionPool,
    read_only: Option<ConnectionPool>,
    timeouts: AtomicU64,
    history: PoolHistory,
    clock: Arc<dyn Clock>,
}

impl PostgresPools {
    pub(crate) fn connect(options: &StorageOptions, trusted: &Arc<RootCertStore>, clock: Arc<dyn Clock>) -> Result<Self> {
        let postgres = options.postgres.clone();
        validate(&postgres)?;
        let given = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
        let runtime_text = given(&postgres.runtime_connection_string);
        let owner_text = given(&postgres.owner_connection_string);
        let (Some(runtime_text), Some(owner_text)) =
            (runtime_text.clone().or_else(|| owner_text.clone()), owner_text.or(runtime_text))
        else {
            return Err(StorageError::invalid_input(
                "Postgres:RuntimeConnectionString (or Postgres:OwnerConnectionString) is required for the \
                 PostgreSQL backend.",
            ));
        };
        let runtime = ConnectionString::parse(&runtime_text)?;
        let owner = ConnectionString::parse(&owner_text)?;
        let read_only = given(&postgres.read_only_connection_string)
            .map(|text| ConnectionString::parse(&text))
            .transpose()?;
        if read_only.as_ref().is_some_and(|connection| connection.user().is_none()) {
            return Err(StorageError::invalid_input(
                "Postgres:ReadOnlyConnectionString must name the role to connect as (Username=...): the migration \
                 grants that role its SELECT privileges.",
            ));
        }

        let roles = Roles {
            runtime: runtime.user().map(str::to_owned),
            owner: owner.user().map(str::to_owned),
            read_only: read_only.as_ref().and_then(|connection| connection.user().map(str::to_owned)),
            is_single: runtime_text == owner_text,
        };
        let command_timeout = postgres.command_timeout;
        let runtime_pool = PoolSettings {
            label: "runtime",
            application_name: "eggmail",
            max_size: runtime.max_pool_size.unwrap_or(postgres.max_pool_size),
            options: timeout_option("statement_timeout", runtime.command_timeout.unwrap_or(command_timeout)),
            connect_timeout: runtime.connect_timeout,
        };
        let owner_pool = PoolSettings {
            label: "owner",
            application_name: "eggmail-owner",
            max_size: OWNER_POOL_SIZE,
            options: String::new(),
            connect_timeout: owner.connect_timeout,
        };
        let coordination_pool = PoolSettings {
            label: "coordination",
            application_name: "eggmail-coordination",
            max_size: COORDINATION_POOL_SIZE,
            options: timeout_option("statement_timeout", command_timeout.min(COORDINATION_TIMEOUT)),
            connect_timeout: runtime.connect_timeout.min(COORDINATION_TIMEOUT),
        };
        Ok(Self {
            history: PoolHistory::new(&postgres),
            runtime: runtime_pool.build(&runtime, trusted)?,
            owner: owner_pool.build(&owner, trusted)?,
            coordination: coordination_pool.build(&runtime, trusted)?,
            read_only: read_only
                .map(|connection| read_only_settings(&connection, &postgres).build(&connection, trusted))
                .transpose()?,
            partitions: Partitions::new(),
            timeouts: AtomicU64::new(0),
            options: postgres,
            roles,
            clock,
        })
    }

    pub(crate) async fn write<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync,
        T: Send,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync,
    {
        let mut attempts = 1;
        loop {
            match self.try_write(part, &input, &work).await {
                Err(error) if error.kind() == StorageErrorKind::Retryable && attempts < MAX_ATTEMPTS => attempts += 1,
                result => return result,
            }
        }
    }

    pub(crate) async fn read<I, T, F>(&self, part: Part, input: I, work: F, in_snapshot: bool) -> Result<T>
    where
        I: Send + Sync,
        T: Send,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync,
    {
        let reader = self.read_only.as_ref().filter(|_| matches!(part, Part::History | Part::Stats));
        let connection = match reader {
            Some(pool) => pool.connection().await?,
            None => self.runtime_connection().await?,
        };
        let session = if in_snapshot {
            PostgresSession::in_transaction(connection, BEGIN_SNAPSHOT)
        } else {
            PostgresSession::new(connection)
        };
        let mut session = Session::Postgres(session);
        let result = work(&mut session, &input).await;
        let result = end(&mut session, result).await;
        if reader.is_some() { result.map_err(name_read_only_timeout) } else { result }
    }

    pub(crate) async fn coordinate(&self) -> Result<Session> {
        Ok(Session::Postgres(PostgresSession::new(self.coordination.connection().await?)))
    }

    pub(crate) async fn coordinate_together(&self) -> Result<Session> {
        Ok(Session::Postgres(PostgresSession::in_transaction(self.coordination.connection().await?, BEGIN)))
    }

    pub(crate) async fn as_owner(&self) -> Result<Session> {
        Ok(Session::Postgres(PostgresSession::new(self.owner.connection().await?)))
    }

    pub(crate) async fn as_owner_together(&self) -> Result<Session> {
        Ok(Session::Postgres(PostgresSession::in_transaction(self.owner.connection().await?, BEGIN)))
    }

    pub(crate) async fn as_runtime(&self) -> Result<Session> {
        Ok(Session::Postgres(PostgresSession::new(self.runtime_connection().await?)))
    }

    pub(crate) async fn as_reader(&self) -> Result<Option<Session>> {
        match &self.read_only {
            Some(pool) => Ok(Some(Session::Postgres(PostgresSession::new(pool.connection().await?)))),
            None => Ok(None),
        }
    }

    pub(crate) fn drop_idle_connections(&self) {
        self.runtime.pool.retain(|_, _| false);
    }

    pub(crate) fn sample(&self) {
        let status = self.runtime.pool.status();
        self.history.add(PoolSample {
            at: self.clock.monotonic(),
            waiting: status.waiting,
            in_use: status.size.saturating_sub(status.available),
            max: status.max_size,
            timeouts: self.timeouts.swap(0, Ordering::Relaxed),
        });
    }

    pub(crate) fn pressure(&self) -> PostgresPressure {
        self.history.measure(self.runtime.pool.status().waiting, self.clock.monotonic())
    }

    pub(crate) fn update_gauges(&self) {
        self.pools().for_each(ConnectionPool::update_gauges);
    }

    pub(crate) fn close(&self) {
        self.pools().for_each(|connections| connections.pool.close());
    }

    fn pools(&self) -> impl Iterator<Item = &ConnectionPool> {
        [&self.runtime, &self.owner, &self.coordination].into_iter().chain(&self.read_only)
    }

    async fn try_write<I, T, F>(&self, part: Part, input: &I, work: &F) -> Result<T>
    where
        I: Send + Sync,
        T: Send,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync,
    {
        let connection = self.runtime_connection().await?;
        let mut session = Session::Postgres(PostgresSession::in_transaction(connection, BEGIN));
        if part == Part::Config {
            session.execute("SELECT pg_advisory_xact_lock($1)", &values![advisory_locks::CONFIG_WRITE]).await?;
        }

        let result = work(&mut session, input).await;
        end(&mut session, result).await
    }

    async fn runtime_connection(&self) -> Result<Object> {
        let result = self.runtime.connection().await;
        if matches!(result, Err(PoolError::Timeout(_))) {
            self.timeouts.fetch_add(1, Ordering::Relaxed);
        }

        Ok(result?)
    }
}

pub(crate) async fn end<T>(session: &mut Session, result: Result<T>) -> Result<T> {
    let Some(session) = session.as_postgres() else {
        return result;
    };
    match result {
        Ok(value) => session.commit().await.map(|()| value),
        Err(error) => {
            session.roll_back().await;
            Err(error)
        }
    }
}

fn name_read_only_timeout(error: StorageError) -> StorageError {
    if error.kind() != StorageErrorKind::QueryTimeout {
        return error;
    }

    StorageError::new(
        StorageErrorKind::QueryTimeout,
        "The read-only query ran past statement_timeout (Postgres:ReadOnlyStatementTimeoutSeconds).",
    )
    .caused_by(error)
}

struct PoolSettings {
    label: &'static str,
    application_name: &'static str,
    max_size: usize,
    options: String,
    connect_timeout: Duration,
}

impl PoolSettings {
    fn build(&self, connection: &ConnectionString, trusted: &Arc<RootCertStore>) -> Result<ConnectionPool> {
        let mut config = connection.config.clone();
        if config.get_application_name().is_none() {
            config.application_name(self.application_name);
        }

        let options = [config.get_options().unwrap_or_default(), &self.options].join(" ");
        if !options.trim().is_empty() {
            config.options(options.trim());
        }

        config.connect_timeout(self.connect_timeout);
        let recycling = ManagerConfig { recycling_method: RecyclingMethod::Fast };
        let manager = Manager::from_config(config, PostgresTls::new(connection, trusted)?, recycling);
        let pool = Pool::builder(manager)
            .max_size(self.max_size)
            .wait_timeout(Some(self.connect_timeout))
            .create_timeout(Some(self.connect_timeout))
            .runtime(Runtime::Tokio1)
            .build()
            .map_err(|error| StorageError::invalid_input("A PostgreSQL pool cannot be created.").caused_by(error))?;
        Ok(ConnectionPool { label: self.label, pool })
    }
}

fn read_only_settings(connection: &ConnectionString, options: &PostgresOptions) -> PoolSettings {
    let timeouts = [
        timeout_option("statement_timeout", options.read_only_statement_timeout),
        timeout_option("idle_in_transaction_session_timeout", options.read_only_idle_in_transaction_timeout),
        "-c default_transaction_read_only=on".to_owned(),
    ];
    PoolSettings {
        label: "readonly",
        application_name: "eggmail-readonly",
        max_size: connection.max_pool_size.unwrap_or(options.read_only_max_pool_size),
        options: timeouts.join(" "),
        connect_timeout: connection.connect_timeout,
    }
}

fn timeout_option(name: &str, timeout: Duration) -> String {
    format!("-c {name}={}", timeout.as_millis())
}

fn validate(options: &PostgresOptions) -> Result<()> {
    if options.max_pool_size < 1 || options.retention_delete_batch_size < 1 || options.command_timeout.is_zero() {
        return Err(StorageError::invalid_input(
            "Postgres options out of range (pool size, batch size, command timeout).",
        ));
    }

    if options.read_only_statement_timeout.is_zero()
        || options.read_only_idle_in_transaction_timeout.is_zero()
        || options.read_only_max_pool_size < 1
    {
        return Err(StorageError::invalid_input(
            "Postgres read-only options out of range (statement timeout, idle-in-transaction timeout, pool size must \
             each be at least 1).",
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests;
