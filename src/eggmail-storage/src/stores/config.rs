mod access;
mod agents;
mod audit;
mod certificates;
mod company_mail;
mod dmarc;
mod domains;
mod gateways;
mod imports;
mod inbound;
mod leases;
mod mailboxes;
mod personal;
mod runtime_state;
mod settings;
mod sign_in;
mod suppressions;
mod tenants;
mod usage;
mod users;
mod webhook_endpoints;

use std::sync::Arc;

use uuid::Uuid;

use super::shared::Shared;
use super::stored::{self, Stored};
use crate::engine::{Part, Session, SqlBuilder, Value, Work};
use crate::error::Result;

#[derive(Clone)]
pub struct ConfigStore {
    pub(super) shared: Arc<Shared>,
}

impl ConfigStore {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    async fn read<I, T, F>(&self, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        self.shared.database.read(Part::Config, input, work).await
    }

    async fn write<I, T, F>(&self, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        self.shared.database.write(Part::Config, input, work).await
    }

    async fn all<T: Stored>(&self, rest: &'static str, parameters: Vec<Value<'static>>) -> Result<Vec<T>> {
        self.read(parameters, move |session, parameters| Box::pin(stored::select(session, rest, parameters))).await
    }

    async fn all_with_ids<T: Stored>(&self, ids: &[Uuid]) -> Result<Vec<T>> {
        self.read(ids.to_vec(), |session, ids| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(stored::select_sql::<T>("WHERE id IN "));
                sql.in_list(ids);
                session.records(sql.sql(), sql.parameters(), T::read).await
            })
        })
        .await
    }

    async fn one<T: Stored>(&self, rest: &'static str, parameters: Vec<Value<'static>>) -> Result<Option<T>> {
        self.read(parameters, move |session, parameters| Box::pin(stored::select_one(session, rest, parameters))).await
    }

    async fn insert<T: Stored>(&self, record: T) -> Result<()> {
        self.write(record, |session, record| Box::pin(stored::insert(session, record))).await
    }

    async fn upsert<T: Stored>(&self, record: T) -> Result<()> {
        self.write(record, |session, record| Box::pin(stored::upsert(session, record))).await
    }

    async fn change(&self, sql: &'static str, parameters: Vec<Value<'static>>) -> Result<u64> {
        self.write(parameters, move |session, parameters| Box::pin(session.execute(sql, parameters))).await
    }
}
