//! Parameterized SQL building shared by the runtime and the code generator.

use std::fmt;

use crate::dialect::{Dialect, write_quoted};

/// The SQL type a NULL parameter should be declared as.
///
/// PostgreSQL infers a parameter type from the bind, so a NULL sent as text
/// cannot be assigned to an integer or timestamp column. Carrying the type
/// keeps nullable updates working on PostgreSQL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NullType {
    Bool,
    I32,
    I64,
    F64,
    Text,
    Bytes,
    DateTime,
    Date,
    Time,
    Decimal,
    Json,
    Uuid,
    ArrayText,
    ArrayI32,
    ArrayI64,
    ArrayF64,
    ArrayBool,
    ArrayUuid,
    ArrayDateTime,
    ArrayDecimal,
    ArrayJson,
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Param {
    Null(NullType),
    Bool(bool),
    I32(i32),
    I64(i64),
    F64(f64),
    Text(String),
    Bytes(Vec<u8>),
    DateTime(chrono::DateTime<chrono::Utc>),
    Date(chrono::NaiveDate),
    Time(chrono::NaiveTime),
    /// An enum value, sent as its database label. `type_name` is the
    /// PostgreSQL enum type; PostgreSQL needs the bind cast to it because the
    /// driver sends it as text.
    Enum {
        value: String,
        type_name: &'static str,
    },
    /// A NULL for an enum column. PostgreSQL needs the cast to type the NULL.
    NullEnum(&'static str),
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
            Param::Null(_) => f.write_str("NULL"),
            Param::Bool(value) => write!(f, "{value}"),
            Param::I32(value) => write!(f, "{value}"),
            Param::I64(value) => write!(f, "{value}"),
            Param::F64(value) => write!(f, "{value}"),
            Param::Text(value) => write!(f, "{value}"),
            Param::Bytes(value) => write!(f, "<{} bytes>", value.len()),
            Param::DateTime(value) => write!(f, "{value}"),
            Param::Date(value) => write!(f, "{value}"),
            Param::Time(value) => write!(f, "{value}"),
            Param::Enum { value, .. } => write!(f, "{value}"),
            Param::NullEnum(_) => f.write_str("NULL"),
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

#[derive(Debug, Clone, Copy)]
enum ArrayKind {
    Text,
    I32,
    I64,
    F64,
    Bool,
    Uuid,
    DateTime,
    Decimal,
    Json,
}

fn array_kind(param: &Param) -> Option<ArrayKind> {
    match param {
        Param::Text(_) => Some(ArrayKind::Text),
        Param::I32(_) => Some(ArrayKind::I32),
        Param::I64(_) => Some(ArrayKind::I64),
        Param::F64(_) => Some(ArrayKind::F64),
        Param::Bool(_) => Some(ArrayKind::Bool),
        Param::Uuid(_) => Some(ArrayKind::Uuid),
        Param::DateTime(_) => Some(ArrayKind::DateTime),
        Param::Decimal(_) => Some(ArrayKind::Decimal),
        Param::Json(_) => Some(ArrayKind::Json),
        _ => None,
    }
}

/// The PostgreSQL array type used to cast a bind of this value.
pub fn array_cast(param: &Param) -> Option<&'static str> {
    Some(match array_kind(param)? {
        ArrayKind::Text => "text[]",
        ArrayKind::I32 => "int4[]",
        ArrayKind::I64 => "int8[]",
        ArrayKind::F64 => "float8[]",
        ArrayKind::Bool => "bool[]",
        ArrayKind::Uuid => "uuid[]",
        ArrayKind::DateTime => "timestamptz[]",
        ArrayKind::Decimal => "numeric[]",
        ArrayKind::Json => "jsonb[]",
    })
}

/// Consume values into one typed array parameter, when they all share a type.
pub fn into_array_param(values: Vec<Param>) -> Option<Param> {
    let kind = array_kind(values.first()?)?;
    macro_rules! take {
        ($variant:ident, $array:ident) => {{
            let mut items = Vec::with_capacity(values.len());
            for value in values {
                match value {
                    Param::$variant(item) => items.push(item),
                    _ => return None,
                }
            }
            Param::$array(items)
        }};
    }
    Some(match kind {
        ArrayKind::Text => take!(Text, ArrayText),
        ArrayKind::I32 => take!(I32, ArrayI32),
        ArrayKind::I64 => take!(I64, ArrayI64),
        ArrayKind::F64 => take!(F64, ArrayF64),
        ArrayKind::Bool => take!(Bool, ArrayBool),
        ArrayKind::Uuid => take!(Uuid, ArrayUuid),
        ArrayKind::DateTime => take!(DateTime, ArrayDateTime),
        ArrayKind::Decimal => take!(Decimal, ArrayDecimal),
        ArrayKind::Json => take!(Json, ArrayJson),
    })
}

/// Whether every value can be bound as one array parameter.
pub fn array_ready(values: &[Param]) -> bool {
    let Some(first) = values.first() else {
        return false;
    };
    if array_cast(first).is_none() {
        return false;
    }
    let kind = std::mem::discriminant(first);
    values
        .iter()
        .all(|value| std::mem::discriminant(value) == kind)
}

/// Typed array parameter built from borrowed values.
pub fn array_param(values: &[Param]) -> Option<Param> {
    into_array_param(values.to_vec())
}

#[derive(Debug, Clone)]
pub struct SqlBuilder {
    sql: String,
    params: Vec<Param>,
    dialect: Dialect,
    next_param: usize,
    has_condition: bool,
    saved_conditions: Vec<bool>,
    aliases: Vec<(&'static str, String)>,
    alias_counter: usize,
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
            aliases: Vec::new(),
            alias_counter: 0,
        }
    }

    pub fn with_capacity(dialect: Dialect, capacity: usize) -> Self {
        Self::with_param_capacity(dialect, capacity, 4)
    }

    /// Reserve room for `params` bind values up front. A batch insert knows
    /// its parameter count, so it avoids the repeated reallocation a growing
    /// `Vec` would do.
    pub fn with_param_capacity(dialect: Dialect, capacity: usize, params: usize) -> Self {
        Self {
            sql: String::with_capacity(capacity),
            params: Vec::with_capacity(params),
            dialect,
            next_param: 1,
            has_condition: false,
            saved_conditions: Vec::new(),
            aliases: Vec::new(),
            alias_counter: 0,
        }
    }

    pub fn dialect(&self) -> Dialect {
        self.dialect
    }

    pub fn push(&mut self, sql: &str) {
        self.sql.push_str(sql);
    }

    pub fn push_ident(&mut self, ident: &str) {
        write_quoted(&mut self.sql, ident);
    }

    pub fn push_qualified(&mut self, table: &str, ident: &str) {
        let effective = self
            .aliases
            .iter()
            .rev()
            .find(|(name, _)| *name == table)
            .map(|(_, alias)| alias.as_str())
            .unwrap_or(table);
        write_quoted(&mut self.sql, effective);
        self.sql.push('.');
        write_quoted(&mut self.sql, ident);
    }

    /// Write a qualified identifier without applying table aliases.
    ///
    /// Relation filters use this for the correlation to the outer row while
    /// their inner condition refers to the aliased subquery table.
    pub fn push_qualified_raw(&mut self, table: &str, ident: &str) {
        write_quoted(&mut self.sql, table);
        self.sql.push('.');
        write_quoted(&mut self.sql, ident);
    }

    /// The name that refers to `table` in the current scope: its innermost
    /// alias when one is open, otherwise the table name itself.
    ///
    /// A relation filter must resolve this *before* opening the alias for the
    /// child, otherwise a self-reference would bind to the child instead of
    /// the enclosing row.
    pub fn current_name(&self, table: &str) -> String {
        self.aliases
            .iter()
            .rev()
            .find(|(name, _)| *name == table)
            .map(|(_, alias)| alias.clone())
            .unwrap_or_else(|| table.to_string())
    }

    /// Write `name.ident`, where `name` already went through [`Self::current_name`].
    pub fn push_qualified_name(&mut self, name: &str, ident: &str) {
        write_quoted(&mut self.sql, name);
        self.sql.push('.');
        write_quoted(&mut self.sql, ident);
    }

    /// Register an alias for `table` and return the generated name.
    ///
    /// Nested relation subqueries can target the same table, so every level
    /// gets its own alias. Callers must call [`Self::close_alias`] when done.
    pub fn open_alias(&mut self, table: &'static str) -> String {
        let alias = format!("rusma_r{}", self.alias_counter);
        self.alias_counter += 1;
        self.aliases.push((table, alias.clone()));
        alias
    }

    pub fn close_alias(&mut self) {
        self.aliases.pop();
    }

    pub fn push_param(&mut self, param: Param) {
        match self.dialect {
            Dialect::Postgres => {
                let _ = fmt::Write::write_fmt(&mut self.sql, format_args!("${}", self.next_param));
                // Enum binds travel as text, so PostgreSQL needs the cast to
                // the enum type for writes, comparisons and IN lists alike.
                match &param {
                    Param::Enum { type_name, .. } | Param::NullEnum(type_name) => {
                        self.sql.push_str("::");
                        write_quoted(&mut self.sql, type_name);
                    }
                    _ => {}
                }
            }
            Dialect::Sqlite => self.sql.push('?'),
        }
        self.next_param += 1;
        self.params.push(param);
    }

    /// `col = ANY($1)`, used when PostgreSQL gets a long `IN` list.
    pub fn push_any(&mut self, column: &str, array: Param) {
        self.begin_condition();
        self.push_ident(column);
        self.push(" = ANY(");
        self.push_param(array);
        self.push(")");
    }

    pub fn push_any_qualified(&mut self, table: &str, column: &str, array: Param) {
        self.begin_condition();
        self.push_qualified(table, column);
        self.push(" = ANY(");
        self.push_param(array);
        self.push(")");
    }

    /// `col <> ALL($1)`, used when PostgreSQL gets a long `NOT IN` list.
    pub fn push_not_any(&mut self, column: &str, array: Param) {
        self.begin_condition();
        self.push_ident(column);
        self.push(" <> ALL(");
        self.push_param(array);
        self.push(")");
    }

    pub fn push_not_any_qualified(&mut self, table: &str, column: &str, array: Param) {
        self.begin_condition();
        self.push_qualified(table, column);
        self.push(" <> ALL(");
        self.push_param(array);
        self.push(")");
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
    fn types_long_in_lists_as_an_array_param() {
        let values = vec![Param::I32(1), Param::I32(2), Param::I32(3)];
        let array = array_param(&values).expect("array");
        assert_eq!(array, Param::ArrayI32(vec![1, 2, 3]));
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        builder.push_any("id", array);
        let (sql, params) = builder.finish();
        assert_eq!(sql, "\"id\" = ANY($1)");
        assert_eq!(params, vec![Param::ArrayI32(vec![1, 2, 3])]);
    }

    #[test]
    fn not_any_uses_all_with_one_array_parameter() {
        let array = Param::ArrayI32(vec![1, 2, 3]);
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        builder.push_not_any("id", array.clone());
        let (sql, params) = builder.finish();
        assert_eq!(sql, "\"id\" <> ALL($1)");
        assert_eq!(params, vec![array]);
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

    #[test]
    fn enum_params_cast_to_the_enum_type_on_postgres() {
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        builder.begin_condition();
        builder.push_eq(
            "role",
            Param::Enum {
                value: "admin".into(),
                type_name: "UserRole",
            },
        );
        builder.begin_condition();
        builder.push_eq("role", Param::NullEnum("UserRole"));
        let (sql, params) = builder.finish();
        assert_eq!(
            sql,
            "\"role\" = $1::\"UserRole\" AND \"role\" = $2::\"UserRole\""
        );
        assert_eq!(params.len(), 2);
    }

    #[test]
    fn enum_params_stay_plain_on_sqlite() {
        let mut builder = SqlBuilder::new(Dialect::Sqlite);
        builder.push_eq(
            "role",
            Param::Enum {
                value: "admin".into(),
                type_name: "UserRole",
            },
        );
        let (sql, _) = builder.finish();
        assert_eq!(sql, "\"role\" = ?");
    }

    #[test]
    fn enum_params_never_become_arrays() {
        let values = vec![
            Param::Enum {
                value: "a".into(),
                type_name: "E",
            },
            Param::Enum {
                value: "b".into(),
                type_name: "E",
            },
        ];
        assert!(!array_ready(&values));
        assert!(array_param(&values).is_none());
    }
}
