//! SQL dialect handling and parameterized query building for Rusma.

pub mod builder;
pub mod dialect;

pub use builder::{Param, SqlBuilder};
pub use dialect::{Dialect, quote_ident};
