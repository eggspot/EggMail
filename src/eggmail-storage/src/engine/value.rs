use std::borrow::Cow;
use std::error::Error;

use bytes::{BufMut as _, Bytes, BytesMut};
use postgres_types::{IsNull, ToSql, Type, to_sql_checked};
use rusqlite::types::{ToSqlOutput, ValueRef};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{instants, text};

const POSTGRES_EPOCH_MILLISECONDS: i64 = 946_684_800_000;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Value<'a> {
    Null,
    Flag(bool),
    Int(i64),
    Text(Cow<'a, str>),
    Bytes(Cow<'a, [u8]>),
    Id(Uuid),
    Time(OffsetDateTime),
    List(Vec<Value<'a>>),
}

macro_rules! values {
    ($($value:expr),* $(,)?) => {
        [$($crate::engine::Value::from($value)),*]
    };
}

pub(crate) use values;

macro_rules! value_from {
    ($($source:ty => |$value:ident| $converted:expr),+ $(,)?) => {
        $(impl<'a> From<$source> for Value<'a> {
            fn from($value: $source) -> Self {
                $converted
            }
        })+
    };
}

value_from! {
    bool => |value| Self::Flag(value),
    i64 => |value| Self::Int(value),
    u8 => |value| Self::Int(i64::from(value)),
    u16 => |value| Self::Int(i64::from(value)),
    i32 => |value| Self::Int(i64::from(value)),
    u32 => |value| Self::Int(i64::from(value)),
    u64 => |value| Self::Int(i64::try_from(value).unwrap_or(i64::MAX)),
    usize => |value| Self::Int(i64::try_from(value).unwrap_or(i64::MAX)),
    &'a str => |value| Self::Text(Cow::Borrowed(value)),
    &'a String => |value| Self::Text(Cow::Borrowed(value)),
    String => |value| Self::Text(Cow::Owned(value)),
    &'a [u8] => |value| Self::Bytes(Cow::Borrowed(value)),
    &'a Vec<u8> => |value| Self::Bytes(Cow::Borrowed(value)),
    &'a Bytes => |value| Self::Bytes(Cow::Borrowed(value)),
    Vec<u8> => |value| Self::Bytes(Cow::Owned(value)),
    Uuid => |value| Self::Id(value),
    OffsetDateTime => |value| Self::Time(value),
}

impl<'a, T: Into<Value<'a>>> From<Option<T>> for Value<'a> {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Null, Into::into)
    }
}

impl<'a> From<&'a Option<String>> for Value<'a> {
    fn from(value: &'a Option<String>) -> Self {
        value.as_ref().into()
    }
}

impl<'a> From<&'a Option<Vec<u8>>> for Value<'a> {
    fn from(value: &'a Option<Vec<u8>>) -> Self {
        value.as_ref().into()
    }
}

impl<'a> Value<'a> {
    pub(crate) fn list<T: Into<Value<'a>>>(items: impl IntoIterator<Item = T>) -> Self {
        Self::List(items.into_iter().map(Into::into).collect())
    }
}

impl rusqlite::ToSql for Value<'_> {
    fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
        Ok(match self {
            Self::Null => ToSqlOutput::Borrowed(ValueRef::Null),
            Self::Flag(value) => ToSqlOutput::from(*value),
            Self::Int(value) => ToSqlOutput::from(*value),
            Self::Text(value) => match text::clean(value) {
                Cow::Borrowed(clean) => ToSqlOutput::from(clean),
                Cow::Owned(clean) => ToSqlOutput::from(clean),
            },
            Self::Bytes(value) => ToSqlOutput::Borrowed(ValueRef::Blob(value)),
            Self::Id(value) => ToSqlOutput::Borrowed(ValueRef::Blob(value.as_bytes())),
            Self::Time(value) => ToSqlOutput::from(instants::to_milliseconds(*value)),
            Self::List(_) => {
                return Err(rusqlite::Error::ToSqlConversionFailure("SQLite has no list parameters".into()));
            }
        })
    }
}

impl ToSql for Value<'_> {
    fn to_sql(&self, ty: &Type, out: &mut BytesMut) -> Result<IsNull, Box<dyn Error + Sync + Send>> {
        match self {
            Self::Null => return Ok(IsNull::Yes),
            Self::Flag(value) => out.put_u8(u8::from(*value)),
            Self::Int(value) => match *ty {
                Type::INT2 => out.put_i16(i16::try_from(*value)?),
                Type::INT4 => out.put_i32(i32::try_from(*value)?),
                Type::INT8 => out.put_i64(*value),
                _ => return Err(format!("a number cannot be sent as {ty}").into()),
            },
            Self::Text(value) => out.put_slice(text::clean(value).as_bytes()),
            Self::Bytes(value) => out.put_slice(value),
            Self::Id(value) => out.put_slice(value.as_bytes()),
            Self::Time(value) => {
                out.put_i64((instants::to_milliseconds(*value) - POSTGRES_EPOCH_MILLISECONDS) * 1000);
            }
            Self::List(items) => return items.to_sql(ty, out),
        }

        Ok(IsNull::No)
    }

    fn accepts(_ty: &Type) -> bool {
        true
    }

    to_sql_checked!();
}

pub(crate) fn time_from_postgres(microseconds: i64) -> OffsetDateTime {
    instants::from_milliseconds(microseconds.div_euclid(1000) + POSTGRES_EPOCH_MILLISECONDS)
}
