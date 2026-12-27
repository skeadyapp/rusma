//! Database row abstraction shared by PostgreSQL and SQLite.
//!
//! `Row` wraps sqlx row types; major upgrades of sqlx or the re-exported value
//! crates are treated as breaking changes.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;
use sqlx::Row as SqlxRow;
use sqlx::postgres::PgRow;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

use crate::error::Error;

#[derive(Debug)]
#[non_exhaustive]
/// A database row.
pub enum Row {
    /// A row returned by PostgreSQL.
    Postgres(PgRow),
    /// A row returned by SQLite.
    Sqlite(SqliteRow),
}

macro_rules! simple_getters {
    ($get:ident, $get_opt:ident, $ty:ty) => {
        /// Read a non-null scalar column.
        pub fn $get(&self, index: usize) -> Result<$ty, Error> {
            match self {
                Row::Postgres(row) => row.try_get::<$ty, _>(index),
                Row::Sqlite(row) => row.try_get::<$ty, _>(index),
            }
            .map_err(Error::from_sqlx)
        }

        /// Read an optional scalar column.
        pub fn $get_opt(&self, index: usize) -> Result<Option<$ty>, Error> {
            match self {
                Row::Postgres(row) => row.try_get::<Option<$ty>, _>(index),
                Row::Sqlite(row) => row.try_get::<Option<$ty>, _>(index),
            }
            .map_err(Error::from_sqlx)
        }
    };
}

macro_rules! array_getters {
    ($get:ident, $get_opt:ident, $ty:ty) => {
        /// Read a non-null PostgreSQL array column.
        pub fn $get(&self, index: usize) -> Result<Vec<$ty>, Error> {
            match self {
                Row::Postgres(row) => row.try_get::<Vec<$ty>, _>(index).map_err(Error::from_sqlx),
                Row::Sqlite(_) => Err(Error::InvalidQuery(
                    "scalar arrays are only supported by PostgreSQL".into(),
                )),
            }
        }

        /// Read an optional PostgreSQL array column.
        pub fn $get_opt(&self, index: usize) -> Result<Option<Vec<$ty>>, Error> {
            match self {
                Row::Postgres(row) => row
                    .try_get::<Option<Vec<$ty>>, _>(index)
                    .map_err(Error::from_sqlx),
                Row::Sqlite(_) => Err(Error::InvalidQuery(
                    "scalar arrays are only supported by PostgreSQL".into(),
                )),
            }
        }
    };
}

impl Row {
    simple_getters!(get_bool, get_opt_bool, bool);
    array_getters!(get_array_string, get_opt_array_string, String);
    array_getters!(get_array_i32, get_opt_array_i32, i32);
    array_getters!(get_array_i64, get_opt_array_i64, i64);
    array_getters!(get_array_f64, get_opt_array_f64, f64);
    array_getters!(get_array_bool, get_opt_array_bool, bool);
    array_getters!(get_array_uuid, get_opt_array_uuid, Uuid);
    array_getters!(get_array_datetime, get_opt_array_datetime, DateTime<Utc>);
    array_getters!(get_array_decimal, get_opt_array_decimal, Decimal);
    array_getters!(get_array_json, get_opt_array_json, Value);
    simple_getters!(get_i32, get_opt_i32, i32);
    simple_getters!(get_i64, get_opt_i64, i64);
    simple_getters!(get_f64, get_opt_f64, f64);
    simple_getters!(get_string, get_opt_string, String);
    simple_getters!(get_bytes, get_opt_bytes, Vec<u8>);
    simple_getters!(get_date, get_opt_date, NaiveDate);
    simple_getters!(get_time, get_opt_time, NaiveTime);

    /// Read a `DateTime<Utc>` column.
    pub fn get_datetime(&self, index: usize) -> Result<DateTime<Utc>, Error> {
        match self {
            Row::Postgres(row) => row.try_get::<DateTime<Utc>, _>(index),
            Row::Sqlite(row) => row.try_get::<DateTime<Utc>, _>(index),
        }
        .map_err(Error::from_sqlx)
    }

    /// Read an optional `DateTime<Utc>` column.
    pub fn get_opt_datetime(&self, index: usize) -> Result<Option<DateTime<Utc>>, Error> {
        match self {
            Row::Postgres(row) => row.try_get::<Option<DateTime<Utc>>, _>(index),
            Row::Sqlite(row) => row.try_get::<Option<DateTime<Utc>>, _>(index),
        }
        .map_err(Error::from_sqlx)
    }

    /// Read a `Uuid` column, accepting SQLite TEXT storage.
    pub fn get_uuid(&self, index: usize) -> Result<Uuid, Error> {
        match self {
            Row::Postgres(row) => row.try_get::<Uuid, _>(index).map_err(Error::from_sqlx),
            Row::Sqlite(row) => {
                // Rusma stores UUIDs as TEXT in SQLite. Read that first and
                // only fall back to the BLOB form older databases used.
                if let Ok(text) = row.try_get::<String, _>(index) {
                    return Uuid::parse_str(&text)
                        .map_err(|error| Error::InvalidQuery(format!("invalid uuid: {error}")));
                }
                row.try_get::<Uuid, _>(index).map_err(Error::from_sqlx)
            }
        }
    }

    /// Read an optional `Uuid` column, accepting SQLite TEXT storage.
    pub fn get_opt_uuid(&self, index: usize) -> Result<Option<Uuid>, Error> {
        match self {
            Row::Postgres(row) => row
                .try_get::<Option<Uuid>, _>(index)
                .map_err(Error::from_sqlx),
            Row::Sqlite(row) => {
                if let Ok(text) = row.try_get::<Option<String>, _>(index) {
                    return text
                        .map(|value| {
                            Uuid::parse_str(&value).map_err(|error| {
                                Error::InvalidQuery(format!("invalid uuid: {error}"))
                            })
                        })
                        .transpose();
                }
                row.try_get::<Option<Uuid>, _>(index)
                    .map_err(Error::from_sqlx)
            }
        }
    }

    /// Read a JSON column.
    pub fn get_json(&self, index: usize) -> Result<Value, Error> {
        match self {
            Row::Postgres(row) => row.try_get::<Value, _>(index).map_err(Error::from_sqlx),
            Row::Sqlite(row) => {
                if let Ok(value) = row.try_get::<Value, _>(index) {
                    return Ok(value);
                }
                let text: String = row.try_get(index).map_err(Error::from_sqlx)?;
                serde_json::from_str(&text)
                    .map_err(|error| Error::InvalidQuery(format!("invalid json: {error}")))
            }
        }
    }

    /// Read an optional JSON column.
    pub fn get_opt_json(&self, index: usize) -> Result<Option<Value>, Error> {
        match self {
            Row::Postgres(row) => row
                .try_get::<Option<Value>, _>(index)
                .map_err(Error::from_sqlx),
            Row::Sqlite(row) => {
                if let Ok(value) = row.try_get::<Option<Value>, _>(index) {
                    return Ok(value);
                }
                let text: Option<String> = row.try_get(index).map_err(Error::from_sqlx)?;
                text.map(|value| {
                    serde_json::from_str(&value)
                        .map_err(|error| Error::InvalidQuery(format!("invalid json: {error}")))
                })
                .transpose()
            }
        }
    }

    /// Read a `Decimal` column.
    pub fn get_decimal(&self, index: usize) -> Result<Decimal, Error> {
        match self {
            Row::Postgres(row) => row.try_get::<Decimal, _>(index).map_err(Error::from_sqlx),
            Row::Sqlite(row) => {
                if let Ok(value) = row.try_get::<String, _>(index) {
                    return value.parse().map_err(|error: rust_decimal::Error| {
                        Error::InvalidQuery(format!("invalid decimal: {error}"))
                    });
                }
                let value: f64 = row.try_get(index).map_err(Error::from_sqlx)?;
                Decimal::try_from(value)
                    .map_err(|error| Error::InvalidQuery(format!("invalid decimal: {error}")))
            }
        }
    }

    /// Read an optional `Decimal` column.
    pub fn get_opt_decimal(&self, index: usize) -> Result<Option<Decimal>, Error> {
        match self {
            Row::Postgres(row) => row
                .try_get::<Option<Decimal>, _>(index)
                .map_err(Error::from_sqlx),
            Row::Sqlite(row) => {
                if let Ok(value) = row.try_get::<Option<String>, _>(index) {
                    return value
                        .map(|value| {
                            value.parse().map_err(|error: rust_decimal::Error| {
                                Error::InvalidQuery(format!("invalid decimal: {error}"))
                            })
                        })
                        .transpose();
                }
                let value: Option<f64> = row.try_get(index).map_err(Error::from_sqlx)?;
                value
                    .map(|value| {
                        Decimal::try_from(value).map_err(|error| {
                            Error::InvalidQuery(format!("invalid decimal: {error}"))
                        })
                    })
                    .transpose()
            }
        }
    }
}

/// Decode one column at a specific index.
pub trait FromColumn: Sized {
    /// Decode this type from one column.
    fn from_column(row: &Row, index: usize) -> Result<Self, Error>;
}

macro_rules! impl_from_column {
    ($ty:ty, $get:ident, $get_opt:ident) => {
        impl FromColumn for $ty {
            fn from_column(row: &Row, index: usize) -> Result<Self, Error> {
                row.$get(index)
            }
        }

        impl FromColumn for Option<$ty> {
            fn from_column(row: &Row, index: usize) -> Result<Self, Error> {
                row.$get_opt(index)
            }
        }
    };
}

impl_from_column!(bool, get_bool, get_opt_bool);
impl_from_column!(i32, get_i32, get_opt_i32);
impl_from_column!(i64, get_i64, get_opt_i64);
impl_from_column!(f64, get_f64, get_opt_f64);
impl_from_column!(String, get_string, get_opt_string);
impl_from_column!(Vec<u8>, get_bytes, get_opt_bytes);
impl_from_column!(DateTime<Utc>, get_datetime, get_opt_datetime);
impl_from_column!(NaiveDate, get_date, get_opt_date);
impl_from_column!(NaiveTime, get_time, get_opt_time);
impl_from_column!(Uuid, get_uuid, get_opt_uuid);
impl_from_column!(Value, get_json, get_opt_json);
impl_from_column!(Decimal, get_decimal, get_opt_decimal);
impl_from_column!(Vec<String>, get_array_string, get_opt_array_string);
impl_from_column!(Vec<i32>, get_array_i32, get_opt_array_i32);
impl_from_column!(Vec<i64>, get_array_i64, get_opt_array_i64);
impl_from_column!(Vec<f64>, get_array_f64, get_opt_array_f64);
impl_from_column!(Vec<bool>, get_array_bool, get_opt_array_bool);
impl_from_column!(Vec<Uuid>, get_array_uuid, get_opt_array_uuid);
impl_from_column!(
    Vec<DateTime<Utc>>,
    get_array_datetime,
    get_opt_array_datetime
);
impl_from_column!(Vec<Decimal>, get_array_decimal, get_opt_array_decimal);
impl_from_column!(Vec<Value>, get_array_json, get_opt_array_json);

/// Convert a row into a value. Used by raw queries.
pub trait FromRusmaRow: Sized {
    /// Decode this type from a row.
    fn from_rusma_row(row: &Row) -> Result<Self, Error>;
}

macro_rules! impl_from_row_scalar {
    ($($ty:ty),* $(,)?) => {
        $(
            impl FromRusmaRow for $ty {
                fn from_rusma_row(row: &Row) -> Result<Self, Error> {
                    <$ty as FromColumn>::from_column(row, 0)
                }
            }
        )*
    };
}

impl_from_row_scalar!(
    bool,
    i32,
    i64,
    f64,
    String,
    Vec<u8>,
    DateTime<Utc>,
    NaiveDate,
    NaiveTime,
    Uuid,
    Value,
    Decimal,
);

impl<T> FromRusmaRow for Option<T>
where
    Option<T>: FromColumn,
{
    fn from_rusma_row(row: &Row) -> Result<Self, Error> {
        <Option<T> as FromColumn>::from_column(row, 0)
    }
}

macro_rules! impl_tuple {
    ($(($($name:ident),+)),* $(,)?) => {
        $(
            impl<$($name: FromColumn),+> FromRusmaRow for ($($name,)+) {
                #[allow(unused_assignments)]
                fn from_rusma_row(row: &Row) -> Result<Self, Error> {
                    let mut index = 0;
                    Ok(($(
                        {
                            let value = $name::from_column(row, index)?;
                            index += 1;
                            value
                        },
                    )+))
                }
            }
        )*
    };
}

impl_tuple!(
    (A),
    (A, B),
    (A, B, C),
    (A, B, C, D),
    (A, B, C, D, E),
    (A, B, C, D, E, F),
    (A, B, C, D, E, F, G),
    (A, B, C, D, E, F, G, H),
);
