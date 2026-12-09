//! SQL dialect handling and parameterized query building for Rusma.

pub mod builder;
pub mod dialect;

pub use builder::{
    NullType, Param, SqlBuilder, array_cast, array_param, array_ready, into_array_param,
};
pub use dialect::{Dialect, quote_ident, write_quoted};
