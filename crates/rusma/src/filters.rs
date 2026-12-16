//! Filter inputs shared by generated models.

use rusma_sql::{Dialect, Param, SqlBuilder};

use crate::client::IntoParam;
use crate::error::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum QueryMode {
    Default,
    Insensitive,
}

#[derive(Debug, Clone)]
pub struct ScalarFilter<T> {
    pub equals: Option<T>,
    pub not: Option<T>,
    pub in_: Option<Vec<T>>,
    pub not_in: Option<Vec<T>>,
    pub lt: Option<T>,
    pub lte: Option<T>,
    pub gt: Option<T>,
    pub gte: Option<T>,
    pub is_null: Option<bool>,
}

impl<T> Default for ScalarFilter<T> {
    fn default() -> Self {
        Self {
            equals: None,
            not: None,
            in_: None,
            not_in: None,
            lt: None,
            lte: None,
            gt: None,
            gte: None,
            is_null: None,
        }
    }
}

impl<T> From<T> for ScalarFilter<T> {
    fn from(value: T) -> Self {
        Self {
            equals: Some(value),
            ..Self::default()
        }
    }
}

impl<T: IntoParam + Clone> ScalarFilter<T> {
    pub fn equals(value: T) -> Self {
        Self {
            equals: Some(value),
            ..Self::default()
        }
    }

    pub fn not(value: T) -> Self {
        Self {
            not: Some(value),
            ..Self::default()
        }
    }

    pub fn is_null(value: bool) -> Self {
        Self {
            is_null: Some(value),
            ..Self::default()
        }
    }

    pub fn push(&self, builder: &mut SqlBuilder, column: &str) -> Result<bool, Error> {
        let mut any = false;
        if let Some(value) = &self.equals {
            push_cmp(builder, column, " = ", value.clone().into_param());
            any = true;
        }
        if let Some(value) = &self.not {
            push_cmp(builder, column, " <> ", value.clone().into_param());
            any = true;
        }
        if let Some(values) = &self.in_ {
            push_in(builder, column, values, false)?;
            any = true;
        }
        if let Some(values) = &self.not_in {
            push_in(builder, column, values, true)?;
            any = true;
        }
        if let Some(value) = &self.lt {
            push_cmp(builder, column, " < ", value.clone().into_param());
            any = true;
        }
        if let Some(value) = &self.lte {
            push_cmp(builder, column, " <= ", value.clone().into_param());
            any = true;
        }
        if let Some(value) = &self.gt {
            push_cmp(builder, column, " > ", value.clone().into_param());
            any = true;
        }
        if let Some(value) = &self.gte {
            push_cmp(builder, column, " >= ", value.clone().into_param());
            any = true;
        }
        if let Some(is_null) = self.is_null {
            builder.begin_condition();
            builder.push_ident(column);
            builder.push(if is_null { " IS NULL" } else { " IS NOT NULL" });
            any = true;
        }
        Ok(any)
    }
}

fn push_cmp(builder: &mut SqlBuilder, column: &str, operator: &str, param: Param) {
    builder.begin_condition();
    builder.push_ident(column);
    builder.push(operator);
    builder.push_param(param);
}

/// Group large literal lists so each boolean term stays moderately sized.
const IN_CHUNK: usize = 1_000;
/// Above this size, PostgreSQL gets one array parameter instead of many.
const ANY_THRESHOLD: usize = 32;

fn push_in<T: IntoParam + Clone>(
    builder: &mut SqlBuilder,
    column: &str,
    values: &[T],
    negate: bool,
) -> Result<(), Error> {
    if values.len() >= ANY_THRESHOLD && builder.dialect() == Dialect::Postgres {
        let params: Vec<Param> = values
            .iter()
            .map(|value| value.clone().into_param())
            .collect();
        if let Some(array) = rusma_sql::into_array_param(params) {
            if negate {
                builder.push_not_any(column, array);
            } else {
                builder.push_any(column, array);
            }
            return Ok(());
        }
    }
    if builder.dialect() == Dialect::Sqlite && values.len() > crate::SQLITE_IN_LIMIT {
        return Err(Error::InvalidQuery(format!(
            "SQLite IN/NOT IN list has {} values; the limit is {}",
            values.len(),
            crate::SQLITE_IN_LIMIT
        )));
    }
    builder.begin_condition();
    if values.is_empty() {
        // Prisma semantics: `in: []` matches nothing, `notIn: []` matches all.
        builder.push(if negate { "1 = 1" } else { "1 = 0" });
        return Ok(());
    }
    if values.len() > IN_CHUNK {
        builder.push("(");
        for (index, chunk) in values.chunks(IN_CHUNK).enumerate() {
            if index > 0 {
                builder.push(if negate { " AND " } else { " OR " });
            }
            builder.push_ident(column);
            builder.push(if negate { " NOT IN (" } else { " IN (" });
            for (position, value) in chunk.iter().enumerate() {
                if position > 0 {
                    builder.push(", ");
                }
                builder.push_param(value.clone().into_param());
            }
            builder.push(")");
        }
        builder.push(")");
        return Ok(());
    }
    builder.push_ident(column);
    builder.push(if negate { " NOT IN (" } else { " IN (" });
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        builder.push_param(value.clone().into_param());
    }
    builder.push(")");
    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct StringFilter {
    pub equals: Option<String>,
    pub not: Option<String>,
    pub in_: Option<Vec<String>>,
    pub not_in: Option<Vec<String>>,
    pub lt: Option<String>,
    pub lte: Option<String>,
    pub gt: Option<String>,
    pub gte: Option<String>,
    pub contains: Option<String>,
    pub starts_with: Option<String>,
    pub ends_with: Option<String>,
    pub mode: Option<QueryMode>,
    pub is_null: Option<bool>,
}

impl From<String> for StringFilter {
    fn from(value: String) -> Self {
        Self::equals(value)
    }
}

impl From<&str> for StringFilter {
    fn from(value: &str) -> Self {
        Self::equals(value)
    }
}

impl StringFilter {
    pub fn equals(value: impl Into<String>) -> Self {
        Self {
            equals: Some(value.into()),
            ..Self::default()
        }
    }

    pub fn contains(value: impl Into<String>) -> Self {
        Self {
            contains: Some(value.into()),
            ..Self::default()
        }
    }

    pub fn starts_with(value: impl Into<String>) -> Self {
        Self {
            starts_with: Some(value.into()),
            ..Self::default()
        }
    }

    pub fn ends_with(value: impl Into<String>) -> Self {
        Self {
            ends_with: Some(value.into()),
            ..Self::default()
        }
    }

    pub fn insensitive(mut self) -> Self {
        self.mode = Some(QueryMode::Insensitive);
        self
    }

    pub fn is_null(value: bool) -> Self {
        Self {
            is_null: Some(value),
            ..Self::default()
        }
    }

    pub fn push(&self, builder: &mut SqlBuilder, column: &str) -> Result<bool, Error> {
        let insensitive = self.mode == Some(QueryMode::Insensitive);
        let mut any = false;
        if let Some(value) = &self.equals {
            if insensitive {
                builder.begin_condition();
                builder.push("LOWER(");
                builder.push_ident(column);
                builder.push(") = LOWER(");
                builder.push_param(Param::Text(value.clone()));
                builder.push(")");
            } else {
                push_cmp(builder, column, " = ", Param::Text(value.clone()));
            }
            any = true;
        }
        if let Some(value) = &self.not {
            if insensitive {
                builder.begin_condition();
                builder.push("LOWER(");
                builder.push_ident(column);
                builder.push(") <> LOWER(");
                builder.push_param(Param::Text(value.clone()));
                builder.push(")");
            } else {
                push_cmp(builder, column, " <> ", Param::Text(value.clone()));
            }
            any = true;
        }
        if let Some(values) = &self.in_ {
            push_in(builder, column, values, false)?;
            any = true;
        }
        if let Some(values) = &self.not_in {
            push_in(builder, column, values, true)?;
            any = true;
        }
        if let Some(value) = &self.lt {
            push_cmp(builder, column, " < ", Param::Text(value.clone()));
            any = true;
        }
        if let Some(value) = &self.lte {
            push_cmp(builder, column, " <= ", Param::Text(value.clone()));
            any = true;
        }
        if let Some(value) = &self.gt {
            push_cmp(builder, column, " > ", Param::Text(value.clone()));
            any = true;
        }
        if let Some(value) = &self.gte {
            push_cmp(builder, column, " >= ", Param::Text(value.clone()));
            any = true;
        }
        if let Some(value) = &self.contains {
            push_like(builder, column, value, LikeKind::Contains, insensitive);
            any = true;
        }
        if let Some(value) = &self.starts_with {
            push_like(builder, column, value, LikeKind::StartsWith, insensitive);
            any = true;
        }
        if let Some(value) = &self.ends_with {
            push_like(builder, column, value, LikeKind::EndsWith, insensitive);
            any = true;
        }
        if let Some(is_null) = self.is_null {
            builder.begin_condition();
            builder.push_ident(column);
            builder.push(if is_null { " IS NULL" } else { " IS NOT NULL" });
            any = true;
        }
        Ok(any)
    }
}

#[derive(Debug, Clone, Copy)]
enum LikeKind {
    Contains,
    StartsWith,
    EndsWith,
}

fn push_like(
    builder: &mut SqlBuilder,
    column: &str,
    value: &str,
    kind: LikeKind,
    insensitive: bool,
) {
    builder.begin_condition();
    builder.push_ident(column);
    let operator = if insensitive && builder.dialect() == Dialect::Postgres {
        " ILIKE "
    } else {
        " LIKE "
    };
    builder.push(operator);
    builder.push_param(Param::Text(like_pattern(value, kind)));
    builder.push(" ESCAPE '\\'");
}

/// Escape LIKE wildcards so user input is matched literally.
fn like_pattern(value: &str, kind: LikeKind) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    if matches!(kind, LikeKind::Contains | LikeKind::EndsWith) {
        out.push('%');
    }
    for ch in value.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
    if matches!(kind, LikeKind::Contains | LikeKind::StartsWith) {
        out.push('%');
    }
    out
}

#[derive(Debug, Clone)]
pub struct ListRelationFilter<W> {
    pub some: Option<Box<W>>,
    pub every: Option<Box<W>>,
    pub none: Option<Box<W>>,
}

impl<W> Default for ListRelationFilter<W> {
    fn default() -> Self {
        Self {
            some: None,
            every: None,
            none: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn string_filter_binds_values() {
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        let filter = StringFilter::contains("50% off");
        filter.push(&mut builder, "title").unwrap();
        let (sql, params) = builder.finish();
        assert_eq!(sql, "\"title\" LIKE $1 ESCAPE '\\'");
        assert_eq!(params, vec![Param::Text("%50\\% off%".into())]);
    }

    #[test]
    fn postgres_not_in_uses_all_array_binding() {
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        let filter = ScalarFilter::<i32> {
            not_in: Some((0..40).collect()),
            ..Default::default()
        };
        filter.push(&mut builder, "id").unwrap();
        let (sql, params) = builder.finish();
        assert_eq!(sql, "\"id\" <> ALL($1)");
        assert_eq!(params, vec![Param::ArrayI32((0..40).collect())]);
    }

    #[test]
    fn sqlite_in_limit_is_reported_before_sql() {
        let mut builder = SqlBuilder::new(Dialect::Sqlite);
        let filter = ScalarFilter::<i32> {
            in_: Some((0..=crate::SQLITE_IN_LIMIT as i32).collect()),
            ..Default::default()
        };
        let error = filter.push(&mut builder, "id").unwrap_err();
        assert!(matches!(error, Error::InvalidQuery(_)), "{error:?}");
        assert!(builder.sql().is_empty());
    }

    #[test]
    fn empty_in_matches_nothing() {
        let mut builder = SqlBuilder::new(Dialect::Postgres);
        let filter = ScalarFilter::<i32> {
            equals: None,
            not: None,
            in_: Some(Vec::new()),
            not_in: None,
            lt: None,
            lte: None,
            gt: None,
            gte: None,
            is_null: None,
        };
        filter.push(&mut builder, "id").unwrap();
        assert_eq!(builder.sql(), "1 = 0");
    }
}
