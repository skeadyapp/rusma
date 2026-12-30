//! Rusma is a schema-driven ORM for Rust. It reads `schema.prisma` through the
//! `rusma` CLI, generates plain Rust modules, and runs typed queries on SQLite
//! and PostgreSQL through sqlx.
//!
//! This crate is the runtime. Generated modules re-export it, so application
//! code usually imports `Client`, filters, and `query!` from the generated
//! `rusma` module:
//!
//! ```rust,ignore
//! mod rusma;
//!
//! use rusma::*;
//!
//! #[tokio::main]
//! async fn main() -> rusma::Result<()> {
//!     let db = Client::new("sqlite:./dev.db").await?;
//!
//!     let user = db
//!         .user()
//!         .create(UserCreateInput {
//!             email: "ada@example.com".into(),
//!             ..Default::default()
//!         })
//!         .exec()
//!         .await?;
//!
//!     let users = rusma::query!(db.user.find_many {
//!         where: { email: { contains: "@example.com" } },
//!         orderBy: { createdAt: desc },
//!     })
//!     .await?;
//!
//!     println!("created {}; found {}", user.email, users.len());
//!     Ok(())
//! }
//! ```
//!
//! # Features
//!
//! - `macros` (default): exports the `query!` macro.
//! - `tls` (default): enables PostgreSQL TLS through rustls with bundled roots.
//!
//! Turn both off with `default-features = false` when only the typed builders
//! and plain SQLite connections are needed.
//!
//! # Versioning
//!
//! Generated files record `RUSMA_GENERATED_VERSION` and the runtime exports
//! [`RUSMA_VERSION`]. Regenerate committed modules after upgrading the `rusma`
//! runtime or CLI.
//!
//! `0.1.0-rc.2` is a release candidate; pin the exact version until 1.0.

#![warn(missing_docs)]

/// The runtime crate version, paired with `RUSMA_GENERATED_VERSION` in
/// generated files.
pub const RUSMA_VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod client;
pub mod error;
pub mod filters;
pub mod id;
pub mod join;
pub mod migrate;
pub mod model;
pub mod query;
pub mod row;

#[cfg(feature = "macros")]
pub use rusma_macros::query;

pub use chrono::{DateTime, NaiveDate as Date, NaiveTime as Time, Utc};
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
    BigIntColumn, BoolColumn, BytesColumn, Column, Condition, DateColumn, DateTimeColumn,
    DecimalColumn, FloatColumn, IntColumn, JsonColumn, Order, Relation, RelationKind, StringColumn,
    TimeColumn, UuidColumn, and, not, or,
};
pub use row::{FromColumn, FromRusmaRow, Row};
pub use rusma_sql::{Dialect, NullType, Param, SqlBuilder};
pub use rust_decimal::Decimal;
pub use serde_json::Value;
pub use uuid::Uuid;

/// JSON value type used by `Json` columns.
pub type Json = serde_json::Value;

/// Result type returned by Rusma operations.
pub type Result<T> = std::result::Result<T, Error>;

/// SQLite binds one parameter per `IN` value. Lists above this size are
/// rejected with [`Error::InvalidQuery`] before the database sees them, leaving
/// headroom below SQLite's default 32,766-variable ceiling for other binds.
pub(crate) const SQLITE_IN_LIMIT: usize = 30_000;

/// Common runtime types and helpers for application code and generated modules.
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
        BigIntColumn, BoolColumn, BytesColumn, Column, Condition, DateColumn, DateTimeColumn,
        DecimalColumn, FloatColumn, IntColumn, JsonColumn, Order, Relation, RelationKind,
        StringColumn, TimeColumn, UuidColumn, and, not, or,
    };
    pub use crate::row::{FromColumn, FromRusmaRow};
    pub use crate::{Date, DateTime, Decimal, Json, Result, Time, Utc, Uuid};
}
