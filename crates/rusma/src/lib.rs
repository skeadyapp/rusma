//! Rusma runtime. See `AGENTS.md` for the design.

pub mod client;
pub mod error;
pub mod filters;
pub mod id;
pub mod join;
pub mod model;
pub mod query;
pub mod row;

#[cfg(feature = "macros")]
pub use rusma_macros::query;

pub use chrono::{DateTime, Utc};
pub use client::{
    Client, ClientOptions, IntoParam, PgSslMode, RawQuery, SqliteSynchronous, Transaction,
};
pub use error::Error;
pub use filters::{ListRelationFilter, QueryMode, ScalarFilter, StringFilter};
pub use join::{join2, join3, join4};
pub use model::{
    Count, Create, CreateInput, CreateMany, Delete, DeleteMany, FindFirst, FindMany, FindUnique,
    Include, Model, OrderBy, SortOrder, Update, UpdateInput, UpdateMany, Upsert, WhereInput,
    WhereUnique,
};
pub use query::{
    BigIntColumn, BoolColumn, BytesColumn, Column, Condition, DateTimeColumn, DecimalColumn,
    FloatColumn, IntColumn, JsonColumn, Order, Relation, RelationKind, StringColumn, UuidColumn,
    and, not, or,
};
pub use row::{FromColumn, FromRusmaRow, Row};
pub use rusma_sql::{Dialect, NullType, Param, SqlBuilder};
pub use rust_decimal::Decimal;
pub use serde_json::Value;
pub use uuid::Uuid;

pub type Json = serde_json::Value;

pub type Result<T> = std::result::Result<T, Error>;

pub mod prelude {
    pub use crate::client::{Client, IntoParam};
    pub use crate::error::Error;
    pub use crate::filters::{ListRelationFilter, QueryMode, ScalarFilter, StringFilter};
    pub use crate::model::{
        Count, Create, CreateInput, CreateMany, Delete, DeleteMany, FindFirst, FindMany,
        FindUnique, Include, Model, OrderBy, SortOrder, Update, UpdateInput, UpdateMany, Upsert,
        WhereInput, WhereUnique,
    };
    pub use crate::query::{
        BigIntColumn, BoolColumn, BytesColumn, Column, Condition, DateTimeColumn, DecimalColumn,
        FloatColumn, IntColumn, JsonColumn, Order, Relation, RelationKind, StringColumn,
        UuidColumn, and, not, or,
    };
    pub use crate::row::{FromColumn, FromRusmaRow};
    pub use crate::{DateTime, Decimal, Json, Result, Utc, Uuid};
}
