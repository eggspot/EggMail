use std::sync::Arc;

use eggmail_core::{BoxFuture, Clock};
use rustls::RootCertStore;

use super::{Dialect, Session};
use crate::error::Result;
use crate::options::StorageOptions;
use crate::postgres::pools::PostgresPools;
use crate::sqlite::files::SqliteFiles;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    Queue,
    Stats,
    Config,
    History,
    Mail,
}

impl Part {
    pub const ALL: [Self; 5] = [Self::Queue, Self::Stats, Self::Config, Self::History, Self::Mail];

    pub fn name(self) -> &'static str {
        match self {
            Self::Queue => "queue",
            Self::Stats => "stats",
            Self::Config => "config",
            Self::History => "history",
            Self::Mail => "mail",
        }
    }
}

pub(crate) type Work<'s, T> = BoxFuture<'s, Result<T>>;

pub(crate) enum Database {
    Sqlite(SqliteFiles),
    Postgres(PostgresPools),
}

impl Database {
    pub(crate) async fn open_sqlite(options: &StorageOptions, in_memory: bool, clock: Arc<dyn Clock>) -> Result<Self> {
        Ok(Self::Sqlite(SqliteFiles::open(options, in_memory, clock).await?))
    }

    pub(crate) fn connect_postgres(
        options: &StorageOptions,
        trusted: &Arc<RootCertStore>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        Ok(Self::Postgres(PostgresPools::connect(options, trusted, clock)?))
    }

    pub(crate) fn dialect(&self) -> Dialect {
        match self {
            Self::Sqlite(_) => Dialect::Sqlite,
            Self::Postgres(_) => Dialect::Postgres,
        }
    }

    pub(crate) async fn write<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        match self {
            Self::Sqlite(files) => files.write(part, input, work).await,
            Self::Postgres(pools) => pools.write(part, input, work).await,
        }
    }

    pub(crate) async fn lookup<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        match self {
            Self::Sqlite(files) => files.lookup(part, input, work).await,
            Self::Postgres(pools) => pools.read(part, input, work, false).await,
        }
    }

    pub(crate) async fn read<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        match self {
            Self::Sqlite(files) => files.read(part, input, work, false).await,
            Self::Postgres(pools) => pools.read(part, input, work, false).await,
        }
    }

    pub(crate) async fn read_snapshot<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        match self {
            Self::Sqlite(files) => files.read(part, input, work, true).await,
            Self::Postgres(pools) => pools.read(part, input, work, true).await,
        }
    }

    pub(crate) fn as_sqlite(&self) -> Option<&SqliteFiles> {
        match self {
            Self::Sqlite(files) => Some(files),
            Self::Postgres(_) => None,
        }
    }

    pub(crate) fn as_postgres(&self) -> Option<&PostgresPools> {
        match self {
            Self::Sqlite(_) => None,
            Self::Postgres(pools) => Some(pools),
        }
    }

    pub(crate) async fn close(&self) {
        match self {
            Self::Sqlite(files) => files.close().await,
            Self::Postgres(pools) => pools.close(),
        }
    }
}
