use std::error::Error;

use postgres_types::{FromSql, Type};
use time::OffsetDateTime;
use uuid::Uuid;

use super::value::time_from_postgres;
use crate::error::{Result, StorageError};
use crate::instants;
use crate::records::StoredEnum;

pub(crate) struct Row {
    cells: Cells,
    position: usize,
}

enum Cells {
    Sqlite(Vec<rusqlite::types::Value>),
    Postgres(tokio_postgres::Row),
}

impl Row {
    pub(crate) fn of_sqlite(cells: Vec<rusqlite::types::Value>) -> Self {
        Self { cells: Cells::Sqlite(cells), position: 0 }
    }

    pub(crate) fn of_postgres(row: tokio_postgres::Row) -> Self {
        Self { cells: Cells::Postgres(row), position: 0 }
    }

    pub(crate) fn opt_id(&mut self) -> Result<Option<Uuid>> {
        self.next(
            |cell| match cell {
                rusqlite::types::Value::Blob(bytes) => Uuid::from_slice(&bytes).ok(),
                _ => None,
            },
            |StoredId(id)| id,
        )
    }

    pub(crate) fn opt_text(&mut self) -> Result<Option<String>> {
        self.next(
            |cell| match cell {
                rusqlite::types::Value::Text(text) => Some(text),
                _ => None,
            },
            |text: String| text,
        )
    }

    pub(crate) fn opt_int(&mut self) -> Result<Option<i64>> {
        self.next(integer, |StoredInteger(number)| number)
    }

    pub(crate) fn opt_time(&mut self) -> Result<Option<OffsetDateTime>> {
        self.next(|cell| integer(cell).map(instants::from_milliseconds), |StoredTime(time)| time)
    }

    pub(crate) fn opt_flag(&mut self) -> Result<Option<bool>> {
        self.next(|cell| integer(cell).map(|number| number != 0), |flag: bool| flag)
    }

    pub(crate) fn opt_bytes(&mut self) -> Result<Option<Vec<u8>>> {
        self.next(
            |cell| match cell {
                rusqlite::types::Value::Blob(bytes) => Some(bytes),
                _ => None,
            },
            |bytes: Vec<u8>| bytes,
        )
    }

    pub(crate) fn id(&mut self) -> Result<Uuid> {
        let value = self.opt_id()?;
        self.required(value)
    }

    pub(crate) fn text(&mut self) -> Result<String> {
        let value = self.opt_text()?;
        self.required(value)
    }

    pub(crate) fn int(&mut self) -> Result<i64> {
        let value = self.opt_int()?;
        self.required(value)
    }

    pub(crate) fn time(&mut self) -> Result<OffsetDateTime> {
        let value = self.opt_time()?;
        self.required(value)
    }

    pub(crate) fn flag(&mut self) -> Result<bool> {
        let value = self.opt_flag()?;
        self.required(value)
    }

    pub(crate) fn bytes(&mut self) -> Result<Vec<u8>> {
        let value = self.opt_bytes()?;
        self.required(value)
    }

    pub(crate) fn kind<T: StoredEnum>(&mut self) -> Result<T> {
        let number = self.int()?;
        T::of_stored(number).ok_or_else(|| self.damaged(&format!("holds the unknown value {number}")))
    }

    pub(crate) fn small<T: TryFrom<i64>>(&mut self) -> Result<T> {
        let number = self.int()?;
        T::try_from(number).map_err(|_| self.damaged(&format!("holds {number}, which is out of range")))
    }

    pub(crate) fn opt_small<T: TryFrom<i64>>(&mut self) -> Result<Option<T>> {
        let number = self.opt_int()?;
        number
            .map(|number| {
                T::try_from(number).map_err(|_| self.damaged(&format!("holds {number}, which is out of range")))
            })
            .transpose()
    }

    fn next<T, P>(
        &mut self,
        from_sqlite: impl FnOnce(rusqlite::types::Value) -> Option<T>,
        from_postgres: impl FnOnce(P) -> T,
    ) -> Result<Option<T>>
    where
        P: for<'r> FromSql<'r>,
    {
        let position = self.position;
        self.position += 1;
        match &mut self.cells {
            Cells::Sqlite(cells) => {
                let cell = cells.get_mut(position).map(|cell| std::mem::replace(cell, rusqlite::types::Value::Null));
                match cell {
                    None => Err(self.damaged("is missing from the result")),
                    Some(rusqlite::types::Value::Null) => Ok(None),
                    Some(cell) => match from_sqlite(cell) {
                        Some(value) => Ok(Some(value)),
                        None => Err(self.damaged("has another type than expected")),
                    },
                }
            }
            Cells::Postgres(row) => match row.try_get::<_, Option<P>>(position) {
                Ok(value) => Ok(value.map(from_postgres)),
                Err(error) => Err(self.damaged("cannot be read").caused_by(error)),
            },
        }
    }

    fn required<T>(&self, value: Option<T>) -> Result<T> {
        value.ok_or_else(|| self.damaged("is empty"))
    }

    fn damaged(&self, problem: &str) -> StorageError {
        StorageError::damaged(format!("Column {} of a stored row {problem}.", self.position))
    }
}

fn integer(cell: rusqlite::types::Value) -> Option<i64> {
    match cell {
        rusqlite::types::Value::Integer(number) => Some(number),
        _ => None,
    }
}

type FromSqlError = Box<dyn Error + Sync + Send>;

struct StoredId(Uuid);

impl<'r> FromSql<'r> for StoredId {
    fn from_sql(_ty: &Type, raw: &'r [u8]) -> Result<Self, FromSqlError> {
        Ok(Self(Uuid::from_slice(raw)?))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::UUID
    }
}

struct StoredInteger(i64);

impl<'r> FromSql<'r> for StoredInteger {
    fn from_sql(ty: &Type, raw: &'r [u8]) -> Result<Self, FromSqlError> {
        Ok(Self(match *ty {
            Type::INT2 => i64::from(i16::from_sql(ty, raw)?),
            Type::INT4 => i64::from(i32::from_sql(ty, raw)?),
            _ => i64::from_sql(ty, raw)?,
        }))
    }

    fn accepts(ty: &Type) -> bool {
        matches!(*ty, Type::INT2 | Type::INT4 | Type::INT8)
    }
}

struct StoredTime(OffsetDateTime);

impl<'r> FromSql<'r> for StoredTime {
    fn from_sql(_ty: &Type, raw: &'r [u8]) -> Result<Self, FromSqlError> {
        Ok(Self(time_from_postgres(i64::from_be_bytes(raw.try_into()?))))
    }

    fn accepts(ty: &Type) -> bool {
        *ty == Type::TIMESTAMPTZ
    }
}
