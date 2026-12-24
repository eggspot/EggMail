use std::time::Instant;

use deadpool_postgres::Object;
use eggmail_core::BoxFuture;
use eggmail_core::futures::join_all;
use postgres_types::ToSql;

use crate::engine::{Row, Statement, Value};
use crate::error::{Result, StorageError};
use crate::metrics;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Transaction {
    None,
    Wanted(&'static str),
    Open,
}

pub(crate) struct PostgresSession {
    connection: Option<Object>,
    transaction: Transaction,
}

impl PostgresSession {
    pub(crate) fn new(connection: Object) -> Self {
        Self { connection: Some(connection), transaction: Transaction::None }
    }

    pub(crate) fn in_transaction(connection: Object, begin: &'static str) -> Self {
        Self { connection: Some(connection), transaction: Transaction::Wanted(begin) }
    }

    pub(crate) async fn execute(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<u64> {
        measured(self.execute_statement(sql, parameters)).await
    }

    pub(crate) async fn query(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<Vec<Row>> {
        measured(self.query_rows(sql, parameters)).await
    }

    async fn execute_statement(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<u64> {
        let begin = self.open_transaction();
        let connection = connection(&self.connection)?;
        let statement = connection.prepare_cached(sql).await?;
        let parameters = references(parameters);
        Ok(match begin {
            Some(begin) => {
                let (begun, changed) = tokio::join!(
                    biased;
                    connection.batch_execute(begin),
                    connection.execute(&statement, &parameters)
                );
                begun?;
                changed?
            }
            None => connection.execute(&statement, &parameters).await?,
        })
    }

    async fn query_rows(&mut self, sql: &str, parameters: &[Value<'_>]) -> Result<Vec<Row>> {
        let begin = self.open_transaction();
        let connection = connection(&self.connection)?;
        let statement = connection.prepare_cached(sql).await?;
        let parameters = references(parameters);
        let rows = match begin {
            Some(begin) => {
                let (begun, rows) = tokio::join!(
                    biased;
                    connection.batch_execute(begin),
                    connection.query(&statement, &parameters)
                );
                begun?;
                rows?
            }
            None => connection.query(&statement, &parameters).await?,
        };
        Ok(rows.into_iter().map(Row::of_postgres).collect())
    }

    pub(crate) async fn execute_all(&mut self, statements: &[Statement<'_>]) -> Result<Vec<u64>> {
        measured(self.pipeline(statements, false)).await
    }

    pub(crate) async fn finish(&mut self, statements: &[Statement<'_>]) -> Result<Vec<u64>> {
        let commits = self.transaction != Transaction::None;
        let changed = measured(self.pipeline(statements, commits)).await?;
        self.transaction = Transaction::None;
        Ok(changed)
    }

    pub(crate) async fn run_script(&mut self, script: &str) -> Result<()> {
        let begin = self.open_transaction();
        let connection = connection(&self.connection)?;
        if let Some(begin) = begin {
            connection.batch_execute(begin).await?;
        }

        Ok(connection.batch_execute(script).await?)
    }

    pub(crate) async fn release_snapshot(&self) -> Result<()> {
        Ok(connection(&self.connection)?.batch_execute("SELECT 1").await?)
    }

    pub(crate) async fn commit(&mut self) -> Result<()> {
        if self.transaction == Transaction::Open {
            connection(&self.connection)?.batch_execute("COMMIT").await?;
        }

        self.transaction = Transaction::None;
        Ok(())
    }

    pub(crate) async fn roll_back(&mut self) {
        let is_open = self.transaction == Transaction::Open;
        if let Some(connection) = self.connection.as_ref().filter(|_| is_open)
            && connection.batch_execute("ROLLBACK").await.is_ok()
        {
            self.transaction = Transaction::None;
        }
    }

    async fn pipeline(&mut self, statements: &[Statement<'_>], commits: bool) -> Result<Vec<u64>> {
        let begin = self.open_transaction();
        let connection = connection(&self.connection)?;
        let mut prepared = Vec::with_capacity(statements.len());
        for statement in statements {
            prepared.push(connection.prepare_cached(&statement.sql).await?);
        }

        let control = |sql: &'static str| -> BoxFuture<'_, Result<u64, tokio_postgres::Error>> {
            Box::pin(async move { connection.batch_execute(sql).await.map(|()| 0) })
        };
        let mut steps: Vec<BoxFuture<'_, Result<u64, tokio_postgres::Error>>> =
            Vec::with_capacity(statements.len() + 2);
        steps.extend(begin.map(control));
        for (statement, prepared) in statements.iter().zip(&prepared) {
            steps.push(Box::pin(async move { connection.execute(prepared, &references(&statement.parameters)).await }));
        }

        steps.extend(commits.then_some("COMMIT").map(control));
        let mut changed = Vec::with_capacity(statements.len());
        for result in join_all(steps).await {
            changed.push(result?);
        }

        let first = usize::from(begin.is_some());
        Ok(changed[first..first + statements.len()].to_vec())
    }

    fn open_transaction(&mut self) -> Option<&'static str> {
        let Transaction::Wanted(begin) = self.transaction else {
            return None;
        };
        self.transaction = Transaction::Open;
        Some(begin)
    }
}

impl Drop for PostgresSession {
    fn drop(&mut self) {
        if self.transaction == Transaction::Open
            && let Some(connection) = self.connection.take()
        {
            drop(Object::take(connection));
        }
    }
}

async fn measured<T>(command: impl Future<Output = Result<T>>) -> Result<T> {
    let started = Instant::now();
    let result = command.await;
    metrics::COMMAND_DURATION.record(started.elapsed().as_secs_f64());
    if result.is_err() {
        metrics::COMMAND_FAILURES.add(1);
    }

    result
}

fn connection(connection: &Option<Object>) -> Result<&Object> {
    connection.as_ref().ok_or_else(|| StorageError::unavailable("The PostgreSQL connection was given up."))
}

fn references<'v>(parameters: &'v [Value<'_>]) -> Vec<&'v (dyn ToSql + Sync)> {
    parameters.iter().map(|parameter| parameter as &(dyn ToSql + Sync)).collect()
}
