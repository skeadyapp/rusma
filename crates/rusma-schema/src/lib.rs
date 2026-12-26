//! Prisma schema parsing, formatting and validation for Rusma.
//!
//! The parser AST and DDL structs in [`ast`] and [`ddl`] are build-time APIs
//! used by `rusma-codegen` and `rusma-cli`. Their public fields and enum
//! variants are marked unstable and may change in a minor release; generated
//! application code depends only on the `rusma` runtime crate.

pub mod ast;
pub mod config;
pub mod ddl;
pub mod diagnostic;
mod formatter;
pub mod import;
mod lexer;
mod parser;
pub mod validate;

pub use ast::*;
pub use diagnostic::Diagnostic;
pub use formatter::{format, format_expr, quote_string};
pub use parser::parse;

/// Parse and validate a schema, returning every diagnostic that was found.
pub fn parse_and_validate(input: &str) -> Result<Schema, Vec<Diagnostic>> {
    let schema = parse(input).map_err(|error| vec![error])?;
    let errors = validate::validate(&schema);
    if errors.is_empty() {
        Ok(schema)
    } else {
        Err(errors)
    }
}

/// Format a schema string. Parsing and validation must succeed first.
pub fn format_str(input: &str) -> Result<String, Vec<Diagnostic>> {
    let schema = parse_and_validate(input)?;
    Ok(format(&schema))
}

/// Check that `input` parses, validates, and is already formatted.
///
/// Returns the schema and the canonical formatted text.
pub fn check(input: &str) -> Result<(Schema, String), Vec<Diagnostic>> {
    let schema = parse_and_validate(input)?;
    let formatted = format(&schema);
    Ok((schema, formatted))
}

#[cfg(test)]
mod tests;
