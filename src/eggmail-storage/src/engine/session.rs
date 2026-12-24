use super::{Dialect, Row, Statement, Value};
use crate::error::Result;
use crate::postgres::session::PostgresSession;
use crate::sqlite::session::SqliteSession;

pub(crate) enum Session {
    Sqlite(SqliteSession),
    Postgres(PostgresSession),
}

impl Session {
    pub(crate) fn dialect(&self) -> Dialect {
        match self {
            Self::Sqlite(_) => Dialect::Sqlite,
            Self::Postgres(_) => Dialect::Postgres,
        }
    }

    pub(crate) async fn execute(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<u64> {
        match self {
            Self::Sqlite(session) => session.execute(sql, parameters),
            Self::Postgres(session) => session.execute(sql, parameters).await,
        }
    }

    pub(crate) async fn query(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<Vec<Row>> {
        match self {
            Self::Sqlite(session) => session.query(sql, parameters),
            Self::Postgres(session) => session.query(sql, parameters).await,
        }
    }

    pub(crate) async fn first(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<Option<Row>> {
        Ok(self.query(sql, parameters).await?.into_iter().next())
    }

    pub(crate) async fn records<T>(
        &mut self,
        sql: &str,
        parameters: &[Value<'_>],
        read: impl Fn(&mut Row) -> Result<T>,
    ) -> Result<Vec<T>> {
        self.query(sql, parameters).await?.iter_mut().map(read).collect()
    }

    pub(crate) async fn record<T>(
        &mut self,
        sql: &str,
        parameters: &[Value<'_>],
        read: impl FnOnce(&mut Row) -> Result<T>,
    ) -> Result<Option<T>> {
        self.first(sql, parameters).await?.as_mut().map(read).transpose()
    }

    pub(crate) async fn execute_all(&mut self, statements: &[Statement<'_>]) -> Result<Vec<u64>> {
        match self {
            Self::Sqlite(session) => session.execute_all(statements),
            Self::Postgres(session) => session.execute_all(statements).await,
        }
    }

    pub(crate) async fn finish(&mut self, statements: &[Statement<'_>]) -> Result<Vec<u64>> {
        match self {
            Self::Sqlite(session) => session.execute_all(statements),
            Self::Postgres(session) => session.finish(statements).await,
        }
    }

    pub(crate) async fn run_script(&mut self, script: &str) -> Result<()> {
        match self {
            Self::Sqlite(session) => session.run_script(script),
            Self::Postgres(session) => session.run_script(script).await,
        }
    }

    pub(crate) fn as_sqlite(&mut self) -> Option<&mut SqliteSession> {
        match self {
            Self::Sqlite(session) => Some(session),
            Self::Postgres(_) => None,
        }
    }

    pub(crate) fn as_postgres(&mut self) -> Option<&mut PostgresSession> {
        match self {
            Self::Sqlite(_) => None,
            Self::Postgres(session) => Some(session),
        }
    }
}
