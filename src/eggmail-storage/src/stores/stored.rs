use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::engine::{Placeholders, Row, Session, Statement, Value};
use crate::error::{Result, StorageError};

pub(crate) trait Stored: Sized + Send + Sync + 'static {
    const TABLE: &'static str;
    const KEY: &'static [&'static str];
    const COLUMNS: &'static [&'static str];

    fn values(&self) -> Vec<Value<'_>>;

    fn read(row: &mut Row) -> Result<Self>;
}

macro_rules! stored {
    ($record:ident in $table:literal by [$($key:literal),+] { $($field:ident $(as $column:literal)?: $kind:ident),+ $(,)? }) => {
        impl $crate::stores::stored::Stored for $record {
            const TABLE: &'static str = $table;
            const KEY: &'static [&'static str] = &[$($key),+];
            const COLUMNS: &'static [&'static str] = &[$(stored!(@column $field $($column)?)),+];

            fn values(&self) -> Vec<$crate::engine::Value<'_>> {
                vec![$(stored!(@value $kind self $field)),+]
            }

            fn read(row: &mut $crate::engine::Row) -> $crate::error::Result<Self> {
                Ok(Self { $($field: stored!(@read $kind row)),+ })
            }
        }
    };
    (@column $field:ident) => { stringify!($field) };
    (@column $field:ident $column:literal) => { $column };
    (@value json $record:ident $field:ident) => {
        $crate::engine::Value::from($crate::stores::stored::to_json(&$record.$field))
    };
    (@value name $record:ident $field:ident) => { $crate::engine::Value::from($record.$field.name()) };
    (@value owner $record:ident $field:ident) => {
        $crate::engine::Value::from($record.$field.unwrap_or(uuid::Uuid::nil()))
    };
    (@value text $record:ident $field:ident) => { $crate::engine::Value::from(&$record.$field) };
    (@value opt_text $record:ident $field:ident) => { $crate::engine::Value::from(&$record.$field) };
    (@value bytes $record:ident $field:ident) => { $crate::engine::Value::from(&$record.$field) };
    (@value opt_bytes $record:ident $field:ident) => { $crate::engine::Value::from(&$record.$field) };
    (@value $kind:ident $record:ident $field:ident) => { $crate::engine::Value::from($record.$field) };
    (@read json $row:ident) => { $crate::stores::stored::of_json(&$row.text()?)? };
    (@read name $row:ident) => { $crate::stores::stored::of_name(&$row.text()?)? };
    (@read owner $row:ident) => { Some($row.id()?).filter(|id| !id.is_nil()) };
    (@read $kind:ident $row:ident) => { $row.$kind()? };
}

pub(crate) use stored;

pub(crate) trait Named: Sized {
    fn of_stored_name(name: &str) -> Option<Self>;
}

pub(crate) fn of_name<T: Named>(name: &str) -> Result<T> {
    T::of_stored_name(name).ok_or_else(|| StorageError::damaged(format!("A stored row holds the unknown name {name}.")))
}

pub(crate) fn to_json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

pub(crate) fn of_json<T: DeserializeOwned>(json: &str) -> Result<T> {
    serde_json::from_str(json).map_err(|error| StorageError::damaged("A stored list cannot be read.").caused_by(error))
}

pub(crate) fn columns_of<T: Stored>(table: &str) -> String {
    let columns: Vec<String> = T::COLUMNS.iter().map(|column| format!("{table}.{column}")).collect();
    columns.join(", ")
}

pub(crate) fn select_sql<T: Stored>(rest: &str) -> String {
    format!("SELECT {} FROM {} {rest}", T::COLUMNS.join(", "), T::TABLE)
}

pub(crate) fn insert_sql<T: Stored>() -> String {
    let placeholders = Placeholders::list(1, T::COLUMNS.len());
    format!("INSERT INTO {} ({}) VALUES ({placeholders})", T::TABLE, T::COLUMNS.join(", "))
}

pub(crate) fn upsert_sql<T: Stored>() -> String {
    let changed: Vec<String> = T::COLUMNS
        .iter()
        .filter(|column| !T::KEY.contains(column))
        .map(|column| format!("{column} = excluded.{column}"))
        .collect();
    format!("{} ON CONFLICT ({}) DO UPDATE SET {}", insert_sql::<T>(), T::KEY.join(", "), changed.join(", "))
}

pub(crate) async fn select<T: Stored>(
    session: &mut Session,
    rest: &str,
    parameters: &[Value<'_>],
) -> Result<Vec<T>> {
    session.records(&select_sql::<T>(rest), parameters, T::read).await
}

pub(crate) async fn select_one<T: Stored>(
    session: &mut Session,
    rest: &str,
    parameters: &[Value<'_>],
) -> Result<Option<T>> {
    session.record(&select_sql::<T>(rest), parameters, T::read).await
}

pub(crate) async fn insert<T: Stored>(session: &mut Session, record: &T) -> Result<()> {
    session.execute(&insert_sql::<T>(), &record.values()).await.map(drop)
}

pub(crate) async fn insert_all<T: Stored>(session: &mut Session, records: &[T]) -> Result<()> {
    let sql = insert_sql::<T>();
    let statements: Vec<Statement<'_>> =
        records.iter().map(|record| Statement::new(sql.as_str(), record.values())).collect();
    session.execute_all(&statements).await.map(drop)
}

pub(crate) async fn upsert<T: Stored>(session: &mut Session, record: &T) -> Result<()> {
    session.execute(&upsert_sql::<T>(), &record.values()).await.map(drop)
}

pub(crate) async fn upsert_all<T: Stored>(session: &mut Session, records: &[T]) -> Result<()> {
    let sql = upsert_sql::<T>();
    let statements: Vec<Statement<'_>> =
        records.iter().map(|record| Statement::new(sql.as_str(), record.values())).collect();
    session.execute_all(&statements).await.map(drop)
}

pub(crate) async fn exists(session: &mut Session, from: &str, parameters: &[Value<'_>]) -> Result<bool> {
    let found = session.record(&format!("SELECT EXISTS (SELECT 1 FROM {from})"), parameters, Row::flag).await?;
    Ok(found.unwrap_or(false))
}
