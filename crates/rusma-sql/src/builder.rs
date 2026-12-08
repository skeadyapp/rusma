//! Parameterized SQL building shared by the runtime and the code generator.

use std::fmt;

use crate::dialect::{Dialect, quote_ident};

#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    Null,
    Bool(bool),
    I32(i32),
    I64(i64),
    F64(f64),
    Text(String),
    Bytes(Vec<u8>),
    DateTime(chrono::DateTime<chrono::Utc>),
    Decimal(rust_decimal::Decimal),
    Json(serde_json::Value),
    Uuid(uuid::Uuid),
    ArrayText(Vec<String>),
    ArrayI32(Vec<i32>),
    ArrayI64(Vec<i64>),
    ArrayF64(Vec<f64>),
    ArrayBool(Vec<bool>),
    ArrayUuid(Vec<uuid::Uuid>),
    ArrayDateTime(Vec<chrono::DateTime<chrono::Utc>>),
    ArrayDecimal(Vec<rust_decimal::Decimal>),
    ArrayJson(Vec<serde_json::Value>),
}

impl fmt::Display for Param {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Param::Null => f.write_str("NULL"),
            Param::Bool(value) => write!(f, "{value}"),
            Param::I32(value) => write!(f, "{value}"),
            Param::I64(value) => write!(f, "{value}"),
            Param::F64(value) => write!(f, "{value}"),
            Param::Text(value) => write!(f, "{value}"),
            Param::Bytes(value) => write!(f, "<{} bytes>", value.len()),
            Param::DateTime(value) => write!(f, "{value}"),
            Param::Decimal(value) => write!(f, "{value}"),
            Param::Json(value) => write!(f, "{value}"),
            Param::Uuid(value) => write!(f, "{value}"),
            Param::ArrayText(value) => write!(f, "<{} text values>", value.len()),
            Param::ArrayI32(value) => write!(f, "<{} int values>", value.len()),
            Param::ArrayI64(value) => write!(f, "<{} bigint values>", value.len()),
            Param::ArrayF64(value) => write!(f, "<{} float values>", value.len()),
            Param::ArrayBool(value) => write!(f, "<{} bool values>", value.len()),
            Param::ArrayUuid(value) => write!(f, "<{} uuid values>", value.len()),
            Param::ArrayDateTime(value) => write!(f, "<{} datetime values>", value.len()),
            Param::ArrayDecimal(value) => write!(f, "<{} decimal values>", value.len()),
            Param::ArrayJson(value) => write!(f, "<{} json values>", value.len()),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Mark {
    sql_len: usize,
    param_len: usize,
    next_param: usize,
    has_condition: bool,
    saved_len: usize,
}

#[derive(Debug, Clone)]
pub struct SqlBuilder {
    sql: String,
    params: Vec<Param>,
    dialect: Dialect,
    next_param: usize,
    has_condition: bool,
    saved_conditions: Vec<bool>,
}

impl SqlBuilder {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            sql: String::with_capacity(128),
            params: Vec::new(),
            dialect,
            next_param: 1,
            has_condition: false,
            saved_conditions: Vec::new(),
        }
    }

    pub fn with_capacity(dialect: Dialect, capacity: usize) -> Self {
        Self {
            sql: String::with_capacity(capacity),
            params: Vec::with_capacity(4),
            dialect,
            next_param: 1,
            has_condition: false,
            saved_conditions: Vec::new(),
        }
    }

    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    pub fn push(&mut self, sql: &str) {
        self.sql.push_str(sql);
    }

    pub fn push_ident(&mut self, ident: &str) {
        self.sql.push_str(&quote_ident(ident));
    }

    pub fn push_qualified(&mut self, table: &str, ident: &str) {
        self.sql.push_str(&quote_ident(table));
        self.sql.push('.');
        self.sql.push_str(&quote_ident(ident));
    }

    pub fn push_param(&mut self, param: Param) {
        let placeholder = self.dialect.placeholder(self.next_param);
        self.sql.push_str(&placeholder);
        self.next_param += 1;
        self.params.push(param);
    }

    /// Begin a new conditional clause. Adds ` AND ` between clauses.
    pub fn begin_condition(&mut self) {
        if self.has_condition {
            self.sql.push_str(" AND ");
        }
        self.has_condition = true;
    }

    /// Start a nested condition scope (a subquery).
    pub fn begin_scope(&mut self) {
        self.has_condition = false;
    }

    /// Restore or set the condition flag when returning from a subquery.
    pub fn set_has_condition(&mut self, value: bool) {
        self.has_condition = value;
    }

    /// Enter a parenthesized sub-expression. The caller is responsible for
    /// writing the parentheses and for restoring the checkpoint when the
    /// sub-expression turns out to be empty.
    pub fn begin_group(&mut self) {
        self.saved_conditions.push(self.has_condition);
        self.has_condition = false;
    }

    /// Leave a sub-expression. The group counts as one condition in its parent.
    pub fn end_group(&mut self) {
        self.has_condition = self.saved_conditions.pop().unwrap_or(true);
    }

    pub fn checkpoint(&self) -> Mark {
        Mark {
            sql_len: self.sql.len(),
            param_len: self.params.len(),
            next_param: self.next_param,
            has_condition: self.has_condition,
            saved_len: self.saved_conditions.len(),
        }
    }

    pub fn restore(&mut self, mark: Mark) {
        self.sql.truncate(mark.sql_len);
        self.params.truncate(mark.param_len);
        self.next_param = mark.next_param;
        self.has_condition = mark.has_condition;
        self.saved_conditions.truncate(mark.saved_len);
    }

    pub fn push_eq(&mut self, column: &str, param: Param) {
        self.push_ident(column);
        self.sql.push_str(" = ");
        self.push_param(param);
    }

    pub fn finish(self) -> (String, Vec<Param>) {
        (self.sql, self.params)
    }

    pub fn sql(&self) -> &str {
        &self.sql
    }

    pub fn params(&self) -> &[Param] {
        &self.params
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_postgres_placeholders() {
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        builder.push("SELECT * FROM ");
        builder.push_ident("users");
        builder.push(" WHERE ");
        builder.begin_condition();
        builder.push_eq("id", Param::I64(7));
        builder.begin_condition();
        builder.push_eq("name", Param::Text("a".into()));
        let (sql, params) = builder.finish();
        assert_eq!(
            sql,
            "SELECT * FROM \"users\" WHERE \"id\" = $1 AND \"name\" = $2"
        );
        assert_eq!(params, vec![Param::I64(7), Param::Text("a".into())]);
    }

    #[test]
    fn sqlite_uses_question_marks() {
        let mut builder = SqlBuilder::new(Dialect::Sqlite);
        builder.push_eq("id", Param::I64(7));
        let (sql, _) = builder.finish();
        assert_eq!(sql, "\"id\" = ?");
    }

    #[test]
    fn checkpoint_restores_sql_and_params() {
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        builder.push("SELECT * FROM t");
        let mark = builder.checkpoint();
        builder.push(" WHERE ");
        builder.begin_condition();
        builder.push_eq("a", Param::I32(1));
        builder.restore(mark);
        assert_eq!(builder.sql(), "SELECT * FROM t");
        assert!(builder.params().is_empty());
    }
}
