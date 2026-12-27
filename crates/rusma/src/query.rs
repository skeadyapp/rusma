//! Drizzle-shaped column and condition builders.
//!
//! Columns and conditions carry the model they belong to, so a column from
//! another model cannot be passed to a query builder by accident.

use std::marker::PhantomData;

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;
use uuid::Uuid;

use rusma_sql::{Dialect, Param, SqlBuilder};

use crate::client::IntoParam;
use crate::error::Error;
use crate::model::SortOrder;

#[derive(Debug, Clone, Copy)]
/// A typed column handle carrying its table and column names.
pub struct Column<M, T> {
    table: &'static str,
    column: &'static str,
    _marker: PhantomData<fn() -> (M, T)>,
}

impl<M, T> Column<M, T> {
    /// Create a column handle for a table column.
    pub fn new(table: &'static str, column: &'static str) -> Self {
        Self {
            table,
            column,
            _marker: PhantomData,
        }
    }

    /// Order by this column ascending.
    pub fn asc(&self) -> Order<M> {
        Order::new(self.table, self.column, SortOrder::Asc)
    }

    /// Order by this column descending.
    pub fn desc(&self) -> Order<M> {
        Order::new(self.table, self.column, SortOrder::Desc)
    }

    /// Match NULL values.
    pub fn is_null(&self) -> Condition<M> {
        Condition::wrap(ConditionKind::Null {
            table: self.table,
            column: self.column,
            negate: false,
        })
    }

    /// Match non-NULL values.
    pub fn is_not_null(&self) -> Condition<M> {
        Condition::wrap(ConditionKind::Null {
            table: self.table,
            column: self.column,
            negate: true,
        })
    }
}

impl<M, T: IntoParam + Clone> Column<M, T> {
    /// Match values equal to this value.
    pub fn eq(&self, value: impl Into<T>) -> Condition<M> {
        self.compare(" = ", value.into().into_param())
    }

    /// Match values different from this value.
    pub fn ne(&self, value: impl Into<T>) -> Condition<M> {
        self.compare(" <> ", value.into().into_param())
    }

    /// Match values greater than this value.
    pub fn gt(&self, value: impl Into<T>) -> Condition<M> {
        self.compare(" > ", value.into().into_param())
    }

    /// Match values greater than or equal to this value.
    pub fn gte(&self, value: impl Into<T>) -> Condition<M> {
        self.compare(" >= ", value.into().into_param())
    }

    /// Match values less than this value.
    pub fn lt(&self, value: impl Into<T>) -> Condition<M> {
        self.compare(" < ", value.into().into_param())
    }

    /// Match values less than or equal to this value.
    pub fn lte(&self, value: impl Into<T>) -> Condition<M> {
        self.compare(" <= ", value.into().into_param())
    }

    fn compare(&self, op: &'static str, value: Param) -> Condition<M> {
        Condition::wrap(ConditionKind::Compare {
            table: self.table,
            column: self.column,
            op,
            value,
        })
    }

    /// Match values in this list.
    pub fn in_<I, V>(&self, values: I) -> Condition<M>
    where
        I: IntoIterator<Item = V>,
        V: Into<T>,
    {
        Condition::wrap(ConditionKind::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| value.into().into_param())
                .collect(),
            negate: false,
        })
    }

    /// Exclude values in this list.
    pub fn not_in<I, V>(&self, values: I) -> Condition<M>
    where
        I: IntoIterator<Item = V>,
        V: Into<T>,
    {
        Condition::wrap(ConditionKind::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| value.into().into_param())
                .collect(),
            negate: true,
        })
    }
}

/// Column handle for `Int` fields.
pub type IntColumn<M> = Column<M, i32>;
/// Column handle for `BigInt` fields.
pub type BigIntColumn<M> = Column<M, i64>;
/// Column handle for `Float` fields.
pub type FloatColumn<M> = Column<M, f64>;
/// Column handle for `Boolean` fields.
pub type BoolColumn<M> = Column<M, bool>;
/// Column handle for `Decimal` fields.
pub type DecimalColumn<M> = Column<M, Decimal>;
/// Column handle for `DateTime` fields.
pub type DateTimeColumn<M> = Column<M, DateTime<Utc>>;
/// Column handle for PostgreSQL `Date` fields.
pub type DateColumn<M> = Column<M, NaiveDate>;
/// Column handle for PostgreSQL `Time` fields.
pub type TimeColumn<M> = Column<M, NaiveTime>;
/// Column handle for `Json` fields.
pub type JsonColumn<M> = Column<M, Value>;
/// Column handle for `Bytes` fields.
pub type BytesColumn<M> = Column<M, Vec<u8>>;
/// Column handle for `Uuid` fields.
pub type UuidColumn<M> = Column<M, Uuid>;

#[derive(Debug, Clone, Copy)]
/// A typed string column handle.
pub struct StringColumn<M> {
    table: &'static str,
    column: &'static str,
    _marker: PhantomData<fn() -> M>,
}

impl<M> StringColumn<M> {
    /// Create a string column handle for a table column.
    pub fn new(table: &'static str, column: &'static str) -> Self {
        Self {
            table,
            column,
            _marker: PhantomData,
        }
    }

    /// Order by this column ascending.
    pub fn asc(&self) -> Order<M> {
        Order::new(self.table, self.column, SortOrder::Asc)
    }

    /// Order by this column descending.
    pub fn desc(&self) -> Order<M> {
        Order::new(self.table, self.column, SortOrder::Desc)
    }

    /// Match NULL values.
    pub fn is_null(&self) -> Condition<M> {
        Condition::wrap(ConditionKind::Null {
            table: self.table,
            column: self.column,
            negate: false,
        })
    }

    /// Match non-NULL values.
    pub fn is_not_null(&self) -> Condition<M> {
        Condition::wrap(ConditionKind::Null {
            table: self.table,
            column: self.column,
            negate: true,
        })
    }

    /// Match strings equal to this value.
    pub fn eq(&self, value: impl Into<String>) -> Condition<M> {
        self.compare(" = ", value.into())
    }

    /// Match strings different from this value.
    pub fn ne(&self, value: impl Into<String>) -> Condition<M> {
        self.compare(" <> ", value.into())
    }

    fn compare(&self, op: &'static str, value: String) -> Condition<M> {
        Condition::wrap(ConditionKind::Compare {
            table: self.table,
            column: self.column,
            op,
            value: Param::Text(value),
        })
    }

    /// Match strings containing this value literally.
    pub fn contains(&self, value: impl Into<String>) -> Condition<M> {
        self.like(value, true, true, false)
    }

    /// Match strings containing this value, ignoring case.
    pub fn contains_insensitive(&self, value: impl Into<String>) -> Condition<M> {
        self.like(value, true, true, true)
    }

    /// Match strings starting with this value literally.
    pub fn starts_with(&self, value: impl Into<String>) -> Condition<M> {
        self.like(value, false, true, false)
    }

    /// Match strings starting with this value, ignoring case.
    pub fn starts_with_insensitive(&self, value: impl Into<String>) -> Condition<M> {
        self.like(value, false, true, true)
    }

    /// Match strings ending with this value literally.
    pub fn ends_with(&self, value: impl Into<String>) -> Condition<M> {
        self.like(value, true, false, false)
    }

    /// Match strings ending with this value, ignoring case.
    pub fn ends_with_insensitive(&self, value: impl Into<String>) -> Condition<M> {
        self.like(value, true, false, true)
    }

    fn like(
        &self,
        value: impl Into<String>,
        prefix: bool,
        suffix: bool,
        case_insensitive: bool,
    ) -> Condition<M> {
        Condition::wrap(ConditionKind::Like {
            table: self.table,
            column: self.column,
            pattern: like_pattern(&value.into(), prefix, suffix),
            negate: false,
            case_insensitive,
        })
    }

    /// Match strings in this list.
    pub fn in_<I, V>(&self, values: I) -> Condition<M>
    where
        I: IntoIterator<Item = V>,
        V: Into<String>,
    {
        Condition::wrap(ConditionKind::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| Param::Text(value.into()))
                .collect(),
            negate: false,
        })
    }

    /// Exclude strings in this list.
    pub fn not_in<I, V>(&self, values: I) -> Condition<M>
    where
        I: IntoIterator<Item = V>,
        V: Into<String>,
    {
        Condition::wrap(ConditionKind::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| Param::Text(value.into()))
                .collect(),
            negate: true,
        })
    }
}

fn like_pattern(value: &str, prefix: bool, suffix: bool) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    if prefix {
        out.push('%');
    }
    for ch in value.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    if suffix {
        out.push('%');
    }
    out
}

#[derive(Debug, Clone, Copy)]
/// An ordering term for a model.
pub struct Order<M> {
    table: &'static str,
    column: &'static str,
    direction: SortOrder,
    _marker: PhantomData<fn() -> M>,
}

impl<M> Order<M> {
    /// Create an ordering term.
    pub fn new(table: &'static str, column: &'static str, direction: SortOrder) -> Self {
        Self {
            table,
            column,
            direction,
            _marker: PhantomData,
        }
    }

    /// Return the quoted table name.
    pub fn table(&self) -> &'static str {
        self.table
    }

    /// Return the column name.
    pub fn column(&self) -> &'static str {
        self.column
    }

    /// Return the sort direction.
    pub fn direction(&self) -> SortOrder {
        self.direction
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
/// The kind of relation filter.
pub enum RelationKind {
    /// At least one related row matches.
    Some,
    /// Every related row matches.
    Every,
    /// No related row matches.
    None,
}

#[derive(Debug, Clone, Copy)]
struct RelationData {
    target_table: &'static str,
    target_columns: &'static [&'static str],
    parent_table: &'static str,
    parent_columns: &'static [&'static str],
}

#[derive(Debug, Clone, Copy)]
/// A relation filter handle between parent model `P` and target model `T`.
pub struct Relation<P, T> {
    data: RelationData,
    _marker: PhantomData<fn() -> (P, T)>,
}

impl<P, T> Relation<P, T> {
    /// Create a relation handle from the target and parent key columns.
    pub fn new(
        target_table: &'static str,
        target_columns: &'static [&'static str],
        parent_table: &'static str,
        parent_columns: &'static [&'static str],
    ) -> Self {
        Self {
            data: RelationData {
                target_table,
                target_columns,
                parent_table,
                parent_columns,
            },
            _marker: PhantomData,
        }
    }

    /// Require at least one related row to match.
    pub fn some(self, condition: Condition<T>) -> Condition<P> {
        self.related(RelationKind::Some, condition)
    }

    /// Require every related row to match.
    pub fn every(self, condition: Condition<T>) -> Condition<P> {
        self.related(RelationKind::Every, condition)
    }

    /// Require no related row to match.
    pub fn none(self, condition: Condition<T>) -> Condition<P> {
        self.related(RelationKind::None, condition)
    }

    fn related(self, kind: RelationKind, condition: Condition<T>) -> Condition<P> {
        Condition::wrap(ConditionKind::Relation {
            relation: self.data,
            kind,
            condition: Box::new(condition.kind),
        })
    }
}

#[derive(Debug, Clone)]
enum ConditionKind {
    Compare {
        table: &'static str,
        column: &'static str,
        op: &'static str,
        value: Param,
    },
    Null {
        table: &'static str,
        column: &'static str,
        negate: bool,
    },
    In {
        table: &'static str,
        column: &'static str,
        values: Vec<Param>,
        negate: bool,
    },
    Like {
        table: &'static str,
        column: &'static str,
        pattern: String,
        negate: bool,
        case_insensitive: bool,
    },
    And(Vec<ConditionKind>),
    Or(Vec<ConditionKind>),
    Not(Box<ConditionKind>),
    Relation {
        relation: RelationData,
        kind: RelationKind,
        condition: Box<ConditionKind>,
    },
}

/// A condition bound to the model it filters.
#[derive(Debug, Clone)]
pub struct Condition<M> {
    kind: ConditionKind,
    _marker: PhantomData<fn() -> M>,
}

impl<M> Condition<M> {
    fn wrap(kind: ConditionKind) -> Self {
        Self {
            kind,
            _marker: PhantomData,
        }
    }

    /// Combine this condition with another using AND.
    pub fn and(self, other: Condition<M>) -> Self {
        Self::wrap(ConditionKind::And(vec![self.kind, other.kind]))
    }

    /// Combine this condition with another using OR.
    pub fn or(self, other: Condition<M>) -> Self {
        Self::wrap(ConditionKind::Or(vec![self.kind, other.kind]))
    }

    /// Negate this condition.
    pub fn negate(self) -> Self {
        Self::wrap(ConditionKind::Not(Box::new(self.kind)))
    }

    /// Append the condition SQL and parameters.
    pub fn push(self, builder: &mut SqlBuilder) -> Result<bool, Error> {
        self.kind.push(builder)
    }
}

impl ConditionKind {
    fn push(self, builder: &mut SqlBuilder) -> Result<bool, Error> {
        match self {
            Self::Compare {
                table,
                column,
                op,
                value,
            } => {
                builder.begin_condition();
                builder.push_qualified(table, column);
                builder.push(op);
                builder.push_param(value);
                Ok(true)
            }
            Self::Null {
                table,
                column,
                negate,
            } => {
                builder.begin_condition();
                builder.push_qualified(table, column);
                builder.push(if negate { " IS NOT NULL" } else { " IS NULL" });
                Ok(true)
            }
            Self::In {
                table,
                column,
                values,
                negate,
            } => {
                if values.is_empty() {
                    builder.begin_condition();
                    builder.push(if negate { "1 = 1" } else { "1 = 0" });
                    return Ok(true);
                }
                if values.len() >= 32
                    && builder.dialect() == Dialect::Postgres
                    && rusma_sql::array_ready(&values)
                {
                    let array =
                        rusma_sql::into_array_param(values).expect("checked by array_ready");
                    if negate {
                        builder.push_not_any_qualified(table, column, array);
                    } else {
                        builder.push_any_qualified(table, column, array);
                    }
                    return Ok(true);
                }
                if builder.dialect() == Dialect::Sqlite && values.len() > crate::SQLITE_IN_LIMIT {
                    return Err(Error::InvalidQuery(format!(
                        "SQLite IN/NOT IN list has {} values; the limit is {}",
                        values.len(),
                        crate::SQLITE_IN_LIMIT
                    )));
                }
                builder.begin_condition();
                if values.len() > 1_000 {
                    builder.push("(");
                    let mut values = values.into_iter();
                    let mut first = true;
                    loop {
                        let chunk: Vec<Param> = values.by_ref().take(1_000).collect();
                        if chunk.is_empty() {
                            break;
                        }
                        if !first {
                            builder.push(if negate { " AND " } else { " OR " });
                        }
                        first = false;
                        builder.push_qualified(table, column);
                        builder.push(if negate { " NOT IN (" } else { " IN (" });
                        for (position, value) in chunk.into_iter().enumerate() {
                            if position > 0 {
                                builder.push(", ");
                            }
                            builder.push_param(value);
                        }
                        builder.push(")");
                    }
                    builder.push(")");
                    return Ok(true);
                }
                builder.push_qualified(table, column);
                builder.push(if negate { " NOT IN (" } else { " IN (" });
                for (index, value) in values.into_iter().enumerate() {
                    if index > 0 {
                        builder.push(", ");
                    }
                    builder.push_param(value);
                }
                builder.push(")");
                Ok(true)
            }
            Self::Like {
                table,
                column,
                pattern,
                negate,
                case_insensitive,
            } => {
                builder.begin_condition();
                builder.push_qualified(table, column);
                let operator = if case_insensitive && builder.dialect() == Dialect::Postgres {
                    if negate { " NOT ILIKE " } else { " ILIKE " }
                } else if negate {
                    " NOT LIKE "
                } else {
                    " LIKE "
                };
                builder.push(operator);
                builder.push_param(Param::Text(pattern));
                builder.push(" ESCAPE '\\'");
                Ok(true)
            }
            Self::And(conditions) => push_group(builder, conditions, " AND ", false),
            Self::Or(conditions) if conditions.is_empty() => {
                builder.begin_condition();
                builder.push("1 = 0");
                Ok(true)
            }
            Self::Or(conditions) => push_group(builder, conditions, " OR ", false),
            Self::Not(condition) => {
                let mark = builder.checkpoint();
                builder.begin_condition();
                builder.push("NOT (");
                builder.begin_group();
                let pushed = condition.push(builder)?;
                builder.end_group();
                if pushed {
                    builder.push(")");
                    Ok(true)
                } else {
                    builder.restore(mark);
                    Ok(false)
                }
            }
            Self::Relation {
                relation,
                kind,
                condition,
            } => push_relation(builder, relation, kind, *condition),
        }
    }
}

fn push_group(
    builder: &mut SqlBuilder,
    conditions: Vec<ConditionKind>,
    separator: &str,
    negate: bool,
) -> Result<bool, Error> {
    let mark = builder.checkpoint();
    builder.begin_condition();
    builder.push(if negate { "NOT (" } else { "(" });
    let mut first = true;
    for condition in conditions {
        let condition_mark = builder.checkpoint();
        if !first {
            builder.push(separator);
        }
        builder.push("(");
        builder.begin_group();
        let pushed = condition.push(builder)?;
        builder.end_group();
        if pushed {
            builder.push(")");
            first = false;
        } else {
            builder.restore(condition_mark);
        }
    }
    if first {
        builder.restore(mark);
        Ok(false)
    } else {
        builder.push(")");
        Ok(true)
    }
}

fn push_relation(
    builder: &mut SqlBuilder,
    relation: RelationData,
    kind: RelationKind,
    condition: ConditionKind,
) -> Result<bool, Error> {
    let mark = builder.checkpoint();
    builder.begin_condition();
    builder.push(if kind == RelationKind::Some {
        "EXISTS (SELECT 1 FROM "
    } else {
        "NOT EXISTS (SELECT 1 FROM "
    });
    if relation.target_columns.is_empty()
        || relation.target_columns.len() != relation.parent_columns.len()
    {
        return Err(Error::InvalidQuery(format!(
            "relation between `{}` and `{}` has mismatched columns",
            relation.parent_table, relation.target_table
        )));
    }
    // Resolve the outer row before the child alias shadows the table name.
    let parent_name = builder.current_name(relation.parent_table);
    let alias = builder.open_alias(relation.target_table);
    builder.push_ident(relation.target_table);
    builder.push(" AS ");
    builder.push_ident(&alias);
    builder.push(" WHERE ");
    builder.begin_scope();
    for (index, (target, parent)) in relation
        .target_columns
        .iter()
        .zip(relation.parent_columns)
        .enumerate()
    {
        if index > 0 {
            builder.push(" AND ");
        }
        builder.push_qualified(&alias, target);
        builder.push(" = ");
        builder.push_qualified_name(&parent_name, parent);
    }
    builder.set_has_condition(true);

    let result = match kind {
        RelationKind::Some => {
            condition.push(builder)?;
            true
        }
        RelationKind::None => {
            let inner_mark = builder.checkpoint();
            builder.push(" AND (");
            builder.begin_scope();
            let pushed = condition.push(builder)?;
            if pushed {
                builder.push(")");
                true
            } else {
                builder.restore(inner_mark);
                true
            }
        }
        RelationKind::Every => {
            let inner_mark = builder.checkpoint();
            builder.push(" AND NOT (");
            builder.begin_scope();
            let pushed = condition.push(builder)?;
            if pushed {
                builder.push(")");
                true
            } else {
                builder.restore(inner_mark);
                builder.close_alias();
                builder.restore(mark);
                return Ok(false);
            }
        }
    };
    builder.close_alias();
    builder.push(")");
    builder.set_has_condition(true);
    Ok(result)
}

/// Combine conditions with AND. An empty list adds no condition.
pub fn and<M, const N: usize>(conditions: [Condition<M>; N]) -> Condition<M> {
    Condition::wrap(ConditionKind::And(
        conditions
            .into_iter()
            .map(|condition| condition.kind)
            .collect(),
    ))
}

/// Combine conditions with OR. An empty list matches nothing.
pub fn or<M, const N: usize>(conditions: [Condition<M>; N]) -> Condition<M> {
    Condition::wrap(ConditionKind::Or(
        conditions
            .into_iter()
            .map(|condition| condition.kind)
            .collect(),
    ))
}

/// Negate a condition.
pub fn not<M>(condition: Condition<M>) -> Condition<M> {
    Condition::wrap(ConditionKind::Not(Box::new(condition.kind)))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct User;
    struct Post;

    #[test]
    fn column_conditions_are_parameterized() {
        let condition = StringColumn::<User>::new("User", "email").contains("50% off");
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        condition.push(&mut builder).unwrap();
        let (sql, params) = builder.finish();
        assert_eq!(sql, "\"User\".\"email\" LIKE $1 ESCAPE '\\'");
        assert_eq!(params, vec![Param::Text("%50\\% off%".into())]);
    }

    #[test]
    fn and_or_not_grouping() {
        let condition = and([
            StringColumn::<User>::new("User", "email").ends_with("@example.com"),
            or([
                StringColumn::<User>::new("User", "name").eq("Alice"),
                StringColumn::<User>::new("User", "name").eq("Bob"),
            ]),
        ]);
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        condition.push(&mut builder).unwrap();
        let sql = builder.sql();
        assert!(sql.contains(" AND "));
        assert!(sql.contains(" OR "));
        assert!(sql.starts_with('('));
    }

    #[test]
    fn not_in_uses_all_on_postgres_and_rejects_oversized_sqlite_lists() {
        let condition = IntColumn::<User>::new("User", "id").not_in(0..40);
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        condition.push(&mut builder).unwrap();
        assert_eq!(builder.sql(), "\"User\".\"id\" <> ALL($1)");
        assert_eq!(builder.params(), &[Param::ArrayI32((0..40).collect())]);

        let oversized = IntColumn::<User>::new("User", "id").in_(0..=crate::SQLITE_IN_LIMIT as i32);
        let mut builder = SqlBuilder::new(Dialect::Sqlite);
        let error = oversized.push(&mut builder).unwrap_err();
        assert!(matches!(error, Error::InvalidQuery(_)), "{error:?}");
    }

    #[test]
    fn relation_conditions_stay_on_their_model() {
        let relation: Relation<User, Post> = Relation::new("Post", &["authorId"], "User", &["id"]);
        let condition: Condition<User> =
            relation.some(StringColumn::<Post>::new("Post", "title").eq("Hello"));
        let mut builder = SqlBuilder::new(Dialect::Sqlite);
        condition.push(&mut builder).unwrap();
        assert!(builder.sql().contains("EXISTS"));
    }
}
