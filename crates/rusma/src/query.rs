//! Drizzle-shaped column and condition builders.

use std::marker::PhantomData;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;
use uuid::Uuid;

use rusma_sql::{Dialect, Param, SqlBuilder};

use crate::client::IntoParam;
use crate::error::Error;
use crate::model::SortOrder;

#[derive(Debug, Clone, Copy)]
pub struct Column<T> {
    table: &'static str,
    column: &'static str,
    _marker: PhantomData<T>,
}

impl<T> Column<T> {
    pub fn new(table: &'static str, column: &'static str) -> Self {
        Self {
            table,
            column,
            _marker: PhantomData,
        }
    }

    pub fn asc(&self) -> Order {
        Order::new(self.table, self.column, SortOrder::Asc)
    }

    pub fn desc(&self) -> Order {
        Order::new(self.table, self.column, SortOrder::Desc)
    }

    pub fn is_null(&self) -> Condition {
        Condition::Null {
            table: self.table,
            column: self.column,
            negate: false,
        }
    }

    pub fn is_not_null(&self) -> Condition {
        Condition::Null {
            table: self.table,
            column: self.column,
            negate: true,
        }
    }
}

impl<T: IntoParam + Clone> Column<T> {
    pub fn eq(&self, value: impl Into<T>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " = ",
            value: value.into().into_param(),
        }
    }

    pub fn ne(&self, value: impl Into<T>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " <> ",
            value: value.into().into_param(),
        }
    }

    pub fn gt(&self, value: impl Into<T>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " > ",
            value: value.into().into_param(),
        }
    }

    pub fn gte(&self, value: impl Into<T>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " >= ",
            value: value.into().into_param(),
        }
    }

    pub fn lt(&self, value: impl Into<T>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " < ",
            value: value.into().into_param(),
        }
    }

    pub fn lte(&self, value: impl Into<T>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " <= ",
            value: value.into().into_param(),
        }
    }

    pub fn in_<I, V>(&self, values: I) -> Condition
    where
        I: IntoIterator<Item = V>,
        V: Into<T>,
    {
        Condition::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| value.into().into_param())
                .collect(),
            negate: false,
        }
    }

    pub fn not_in<I, V>(&self, values: I) -> Condition
    where
        I: IntoIterator<Item = V>,
        V: Into<T>,
    {
        Condition::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| value.into().into_param())
                .collect(),
            negate: true,
        }
    }
}

pub type IntColumn = Column<i32>;
pub type BigIntColumn = Column<i64>;
pub type FloatColumn = Column<f64>;
pub type BoolColumn = Column<bool>;
pub type DecimalColumn = Column<Decimal>;
pub type DateTimeColumn = Column<DateTime<Utc>>;
pub type JsonColumn = Column<Value>;
pub type BytesColumn = Column<Vec<u8>>;
pub type UuidColumn = Column<Uuid>;

#[derive(Debug, Clone, Copy)]
pub struct StringColumn {
    table: &'static str,
    column: &'static str,
}

impl StringColumn {
    pub fn new(table: &'static str, column: &'static str) -> Self {
        Self { table, column }
    }

    pub fn asc(&self) -> Order {
        Order::new(self.table, self.column, SortOrder::Asc)
    }

    pub fn desc(&self) -> Order {
        Order::new(self.table, self.column, SortOrder::Desc)
    }

    pub fn is_null(&self) -> Condition {
        Condition::Null {
            table: self.table,
            column: self.column,
            negate: false,
        }
    }

    pub fn is_not_null(&self) -> Condition {
        Condition::Null {
            table: self.table,
            column: self.column,
            negate: true,
        }
    }

    pub fn eq(&self, value: impl Into<String>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " = ",
            value: Param::Text(value.into()),
        }
    }

    pub fn ne(&self, value: impl Into<String>) -> Condition {
        Condition::Compare {
            table: self.table,
            column: self.column,
            op: " <> ",
            value: Param::Text(value.into()),
        }
    }

    pub fn contains(&self, value: impl Into<String>) -> Condition {
        Condition::Like {
            table: self.table,
            column: self.column,
            pattern: like_pattern(&value.into(), true, true),
            negate: false,
            case_insensitive: false,
        }
    }

    pub fn contains_insensitive(&self, value: impl Into<String>) -> Condition {
        Condition::Like {
            table: self.table,
            column: self.column,
            pattern: like_pattern(&value.into(), true, true),
            negate: false,
            case_insensitive: true,
        }
    }

    pub fn starts_with(&self, value: impl Into<String>) -> Condition {
        Condition::Like {
            table: self.table,
            column: self.column,
            pattern: like_pattern(&value.into(), false, true),
            negate: false,
            case_insensitive: false,
        }
    }

    pub fn starts_with_insensitive(&self, value: impl Into<String>) -> Condition {
        Condition::Like {
            table: self.table,
            column: self.column,
            pattern: like_pattern(&value.into(), false, true),
            negate: false,
            case_insensitive: true,
        }
    }

    pub fn ends_with(&self, value: impl Into<String>) -> Condition {
        Condition::Like {
            table: self.table,
            column: self.column,
            pattern: like_pattern(&value.into(), true, false),
            negate: false,
            case_insensitive: false,
        }
    }

    pub fn ends_with_insensitive(&self, value: impl Into<String>) -> Condition {
        Condition::Like {
            table: self.table,
            column: self.column,
            pattern: like_pattern(&value.into(), true, false),
            negate: false,
            case_insensitive: true,
        }
    }

    pub fn in_<I, V>(&self, values: I) -> Condition
    where
        I: IntoIterator<Item = V>,
        V: Into<String>,
    {
        Condition::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| Param::Text(value.into()))
                .collect(),
            negate: false,
        }
    }

    pub fn not_in<I, V>(&self, values: I) -> Condition
    where
        I: IntoIterator<Item = V>,
        V: Into<String>,
    {
        Condition::In {
            table: self.table,
            column: self.column,
            values: values
                .into_iter()
                .map(|value| Param::Text(value.into()))
                .collect(),
            negate: true,
        }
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
pub struct Order {
    table: &'static str,
    column: &'static str,
    direction: SortOrder,
}

impl Order {
    pub fn new(table: &'static str, column: &'static str, direction: SortOrder) -> Self {
        Self {
            table,
            column,
            direction,
        }
    }

    pub fn table(&self) -> &'static str {
        self.table
    }

    pub fn column(&self) -> &'static str {
        self.column
    }

    pub fn direction(&self) -> SortOrder {
        self.direction
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelationKind {
    Some,
    Every,
    None,
}

#[derive(Debug, Clone, Copy)]
pub struct Relation {
    pub target_table: &'static str,
    pub target_column: &'static str,
    pub parent_table: &'static str,
    pub parent_column: &'static str,
}

impl Relation {
    pub fn new(
        target_table: &'static str,
        target_column: &'static str,
        parent_table: &'static str,
        parent_column: &'static str,
    ) -> Self {
        Self {
            target_table,
            target_column,
            parent_table,
            parent_column,
        }
    }

    pub fn some(self, condition: Condition) -> Condition {
        Condition::Relation {
            relation: self,
            kind: RelationKind::Some,
            condition: Box::new(condition),
        }
    }

    pub fn every(self, condition: Condition) -> Condition {
        Condition::Relation {
            relation: self,
            kind: RelationKind::Every,
            condition: Box::new(condition),
        }
    }

    pub fn none(self, condition: Condition) -> Condition {
        Condition::Relation {
            relation: self,
            kind: RelationKind::None,
            condition: Box::new(condition),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Condition {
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
    And(Vec<Condition>),
    Or(Vec<Condition>),
    Not(Box<Condition>),
    Relation {
        relation: Relation,
        kind: RelationKind,
        condition: Box<Condition>,
    },
    Empty,
}

impl Condition {
    pub fn and(self, other: Condition) -> Self {
        Self::And(vec![self, other])
    }

    pub fn or(self, other: Condition) -> Self {
        Self::Or(vec![self, other])
    }

    pub fn negate(self) -> Self {
        Self::Not(Box::new(self))
    }

    pub fn push(&self, builder: &mut SqlBuilder) -> Result<bool, Error> {
        match self {
            Self::Empty => Ok(false),
            Self::Compare {
                table,
                column,
                op,
                value,
            } => {
                builder.begin_condition();
                builder.push_qualified(table, column);
                builder.push(op);
                builder.push_param(value.clone());
                Ok(true)
            }
            Self::Null {
                table,
                column,
                negate,
            } => {
                builder.begin_condition();
                builder.push_qualified(table, column);
                builder.push(if *negate { " IS NOT NULL" } else { " IS NULL" });
                Ok(true)
            }
            Self::In {
                table,
                column,
                values,
                negate,
            } => {
                builder.begin_condition();
                if values.is_empty() {
                    builder.push(if *negate { "1 = 1" } else { "1 = 0" });
                    return Ok(true);
                }
                builder.push_qualified(table, column);
                builder.push(if *negate { " NOT IN (" } else { " IN (" });
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        builder.push(", ");
                    }
                    builder.push_param(value.clone());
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
                let operator = if *case_insensitive && builder.dialect() == Dialect::Postgres {
                    if *negate { " NOT ILIKE " } else { " ILIKE " }
                } else if *negate {
                    " NOT LIKE "
                } else {
                    " LIKE "
                };
                builder.push(operator);
                builder.push_param(Param::Text(pattern.clone()));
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
            } => push_relation(builder, relation, *kind, condition),
        }
    }
}

fn push_group(
    builder: &mut SqlBuilder,
    conditions: &[Condition],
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
    relation: &Relation,
    kind: RelationKind,
    condition: &Condition,
) -> Result<bool, Error> {
    let mark = builder.checkpoint();
    builder.begin_condition();
    builder.push(if kind == RelationKind::Some {
        "EXISTS (SELECT 1 FROM "
    } else {
        "NOT EXISTS (SELECT 1 FROM "
    });
    builder.push_ident(relation.target_table);
    builder.push(" WHERE ");
    builder.begin_scope();
    builder.push_qualified(relation.target_table, relation.target_column);
    builder.push(" = ");
    builder.push_qualified(relation.parent_table, relation.parent_column);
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
                builder.restore(mark);
                return Ok(false);
            }
        }
    };
    builder.push(")");
    builder.set_has_condition(true);
    Ok(result)
}

pub fn and<const N: usize>(conditions: [Condition; N]) -> Condition {
    Condition::And(conditions.into_iter().collect())
}

pub fn or<const N: usize>(conditions: [Condition; N]) -> Condition {
    Condition::Or(conditions.into_iter().collect())
}

pub fn not(condition: Condition) -> Condition {
    Condition::Not(Box::new(condition))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_conditions_are_parameterized() {
        let condition = StringColumn::new("User", "email").contains("50% off");
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        condition.push(&mut builder).unwrap();
        let (sql, params) = builder.finish();
        assert_eq!(sql, "\"User\".\"email\" LIKE $1 ESCAPE '\\'");
        assert_eq!(params, vec![Param::Text("%50\\% off%".into())]);
    }

    #[test]
    fn and_or_not_grouping() {
        let condition = and([
            StringColumn::new("User", "email").ends_with("@example.com"),
            or([
                StringColumn::new("User", "name").eq("Alice"),
                StringColumn::new("User", "name").eq("Bob"),
            ]),
        ]);
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        condition.push(&mut builder).unwrap();
        let sql = builder.sql();
        assert!(sql.contains(" AND "));
        assert!(sql.contains(" OR "));
        assert!(sql.starts_with('('));
    }
}
