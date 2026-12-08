//! Model traits and the query builders generated delegates return.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

use rusma_sql::{Dialect, Param, SqlBuilder};

use crate::client::Client;
use crate::error::Error;
use crate::query::Condition;
use crate::row::Row;

pub trait WhereInput: Default + Send + Sync {
    /// Push conditions. Returns true when at least one condition was added.
    fn push(&self, builder: &mut SqlBuilder) -> Result<bool, Error>;
}

pub trait WhereUnique: Send + Sync {
    fn push(&self, builder: &mut SqlBuilder) -> Result<(), Error>;
    fn columns(&self) -> Result<Vec<&'static str>, Error>;

    /// Return the primary key value when the input contains exactly the
    /// primary key and nothing else. This enables the constant-SQL fast path.
    fn primary_key(&self) -> Option<Param> {
        None
    }
}

pub trait OrderBy: Send + Sync {
    fn push(&self, builder: &mut SqlBuilder) -> Result<(), Error>;
}

pub trait CreateInput: Send + Sync {
    fn values(&self) -> Result<Vec<(&'static str, Param)>, Error>;
}

pub trait UpdateInput: Send + Sync {
    fn values(&self) -> Result<Vec<(&'static str, Param)>, Error>;
}

pub trait Include: Default + Send + Sync {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortOrder {
    Asc,
    Desc,
}

impl SortOrder {
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::Asc => " ASC",
            Self::Desc => " DESC",
        }
    }
}

pub trait Model: Sized + Send + Sync + 'static {
    const TABLE: &'static str;
    const COLUMNS: &'static [&'static str];
    const SELECT_ALL_SQL: &'static str;
    const FIND_UNIQUE_SQL: Option<&'static str>;
    const COUNT_SQL: &'static str;

    type WhereInput: WhereInput;
    type WhereUniqueInput: WhereUnique;
    type OrderByInput: OrderBy;
    type Include: Include;
    type CreateInput: CreateInput;
    type UpdateInput: UpdateInput;

    fn from_row(row: &Row) -> Result<Self, Error>;

    fn load_includes<'a>(
        client: &'a Client,
        rows: &'a mut [Self],
        include: &'a Self::Include,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;
}

/// Build a single PostgreSQL `INSERT ... SELECT * FROM UNNEST(...)` statement.
///
/// This turns 1,000 rows into one statement with one array parameter per
/// column instead of thousands of scalar bind parameters. It falls back to the
/// portable multi-row INSERT when a column has NULLs or mixed types.
fn postgres_unnest_insert<M: Model>(
    columns: &[&'static str],
    rows: &[Vec<(&'static str, Param)>],
) -> Option<SqlBuilder> {
    let mut arrays = Vec::with_capacity(columns.len());
    for index in 0..columns.len() {
        let first = rows.first()?.get(index)?.1.clone();
        match first {
            Param::Null(_) => return None,
            Param::Text(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::Text(value) => values.push(value.clone()),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayText(values), "text[]"));
            }
            Param::I32(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::I32(value) => values.push(*value),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayI32(values), "int4[]"));
            }
            Param::I64(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::I64(value) => values.push(*value),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayI64(values), "int8[]"));
            }
            Param::F64(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::F64(value) => values.push(*value),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayF64(values), "float8[]"));
            }
            Param::Bool(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::Bool(value) => values.push(*value),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayBool(values), "bool[]"));
            }
            Param::Uuid(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::Uuid(value) => values.push(*value),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayUuid(values), "uuid[]"));
            }
            Param::DateTime(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::DateTime(value) => values.push(*value),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayDateTime(values), "timestamptz[]"));
            }
            Param::Decimal(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::Decimal(value) => values.push(*value),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayDecimal(values), "numeric[]"));
            }
            Param::Json(_) => {
                let mut values = Vec::with_capacity(rows.len());
                for row in rows {
                    match &row[index].1 {
                        Param::Json(value) => values.push(value.clone()),
                        _ => return None,
                    }
                }
                arrays.push((Param::ArrayJson(values), "jsonb[]"));
            }
            _ => return None,
        }
    }
    let mut builder = SqlBuilder::with_capacity(Dialect::Postgres, 64 + columns.len() * 16);
    builder.push("INSERT INTO ");
    builder.push_ident(M::TABLE);
    builder.push(" (");
    for (index, column) in columns.iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        builder.push_ident(column);
    }
    builder.push(") SELECT * FROM UNNEST(");
    for (index, (param, cast)) in arrays.into_iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        builder.push_param(param);
        builder.push("::");
        builder.push(cast);
    }
    builder.push(")");
    Some(builder)
}

pub fn push_columns<M: Model>(builder: &mut SqlBuilder) {
    for (index, column) in M::COLUMNS.iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        builder.push_ident(column);
    }
}

fn push_filters<M, W: WhereInput>(
    builder: &mut SqlBuilder,
    where_input: Option<&W>,
    conditions: &[Condition<M>],
) -> Result<bool, Error> {
    let mark = builder.checkpoint();
    builder.push(" WHERE ");
    let mut any = false;
    if let Some(input) = where_input {
        any |= input.push(builder)?;
    }
    for condition in conditions {
        any |= condition.push(builder)?;
    }
    if !any {
        builder.restore(mark);
    }
    Ok(any)
}

pub struct FindMany<'a, M: Model> {
    client: &'a Client,
    where_input: Option<M::WhereInput>,
    conditions: Vec<Condition<M>>,
    order_by: Vec<M::OrderByInput>,
    take: Option<i64>,
    skip: Option<i64>,
    include: Option<M::Include>,
}

impl<'a, M: Model> FindMany<'a, M> {
    pub fn new(client: &'a Client) -> Self {
        Self {
            client,
            where_input: None,
            conditions: Vec::new(),
            order_by: Vec::new(),
            take: None,
            skip: None,
            include: None,
        }
    }

    #[must_use]
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.where_input = Some(input);
        self
    }

    /// Add a Drizzle-shaped condition. Multiple filters are combined with AND.
    #[must_use]
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.conditions.push(condition);
        self
    }

    #[must_use]
    pub fn order_by<I: Into<M::OrderByInput>>(mut self, input: I) -> Self {
        self.order_by.push(input.into());
        self
    }

    #[must_use]
    pub fn take(mut self, value: i64) -> Self {
        self.take = Some(value);
        self
    }

    #[must_use]
    pub fn skip(mut self, value: i64) -> Self {
        self.skip = Some(value);
        self
    }

    #[must_use]
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    pub async fn exec(self) -> Result<Vec<M>, Error> {
        if self.take.is_some_and(|take| take < 0) {
            return Err(Error::InvalidQuery(
                "take must be zero or greater; order the query descending instead".into(),
            ));
        }
        if self.where_input.is_none()
            && self.conditions.is_empty()
            && self.order_by.is_empty()
            && self.take.is_none()
            && self.skip.is_none()
        {
            let mut rows = self
                .client
                .fetch_models_static::<M>(M::SELECT_ALL_SQL, Vec::new())
                .await?;
            if let Some(include) = &self.include {
                M::load_includes(self.client, &mut rows, include).await?;
            }
            return Ok(rows);
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 128);
        builder.push(M::SELECT_ALL_SQL);
        push_filters(&mut builder, self.where_input.as_ref(), &self.conditions)?;
        if !self.order_by.is_empty() {
            builder.push(" ORDER BY ");
            for (index, order) in self.order_by.iter().enumerate() {
                if index > 0 {
                    builder.push(", ");
                }
                order.push(&mut builder)?;
            }
        }
        if let Some(take) = self.take {
            builder.push(" LIMIT ");
            builder.push_param(Param::I64(take));
        }
        if let Some(skip) = self.skip {
            if self.take.is_none() && builder.dialect() == Dialect::Sqlite {
                builder.push(" LIMIT -1");
            }
            builder.push(" OFFSET ");
            builder.push_param(Param::I64(skip));
        }
        let mut rows = self.client.fetch_models::<M>(builder).await?;
        if let Some(include) = &self.include {
            M::load_includes(self.client, &mut rows, include).await?;
        }
        Ok(rows)
    }

    /// Execute the same query but return raw rows for a custom projection.
    pub async fn exec_rows(self, columns: &[&'static str]) -> Result<Vec<Row>, Error> {
        if columns.is_empty() {
            return Err(Error::InvalidQuery(
                "select needs at least one field".into(),
            ));
        }
        if self.take.is_some_and(|take| take < 0) {
            return Err(Error::InvalidQuery(
                "take must be zero or greater; order the query descending instead".into(),
            ));
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 128);
        builder.push("SELECT ");
        for (index, column) in columns.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(" FROM ");
        builder.push_ident(M::TABLE);
        push_filters(&mut builder, self.where_input.as_ref(), &self.conditions)?;
        if !self.order_by.is_empty() {
            builder.push(" ORDER BY ");
            for (index, order) in self.order_by.iter().enumerate() {
                if index > 0 {
                    builder.push(", ");
                }
                order.push(&mut builder)?;
            }
        }
        if let Some(take) = self.take {
            builder.push(" LIMIT ");
            builder.push_param(Param::I64(take));
        }
        if let Some(skip) = self.skip {
            if self.take.is_none() && builder.dialect() == Dialect::Sqlite {
                builder.push(" LIMIT -1");
            }
            builder.push(" OFFSET ");
            builder.push_param(Param::I64(skip));
        }
        let (sql, params) = builder.finish();
        self.client.fetch_rows(&sql, params).await
    }
}

pub struct FindFirst<'a, M: Model> {
    inner: FindMany<'a, M>,
}

impl<'a, M: Model> FindFirst<'a, M> {
    pub fn new(client: &'a Client) -> Self {
        Self {
            inner: FindMany::new(client),
        }
    }

    #[must_use]
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.inner.where_input = Some(input);
        self
    }

    #[must_use]
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.inner.conditions.push(condition);
        self
    }

    #[must_use]
    pub fn order_by<I: Into<M::OrderByInput>>(mut self, input: I) -> Self {
        self.inner.order_by.push(input.into());
        self
    }

    #[must_use]
    pub fn skip(mut self, value: i64) -> Self {
        self.inner.skip = Some(value);
        self
    }

    #[must_use]
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.inner.include = Some(input.into());
        self
    }

    pub async fn exec(mut self) -> Result<Option<M>, Error> {
        self.inner.take = Some(1);
        let mut rows = self.inner.exec().await?;
        Ok(rows.pop())
    }

    pub async fn exec_rows(mut self, columns: &[&'static str]) -> Result<Option<Row>, Error> {
        self.inner.take = Some(1);
        let mut rows = self.inner.exec_rows(columns).await?;
        Ok(rows.pop())
    }
}

pub struct FindUnique<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> FindUnique<'a, M> {
    pub fn new(client: &'a Client, input: M::WhereUniqueInput) -> Self {
        Self {
            client,
            where_input: input,
            include: None,
        }
    }

    #[must_use]
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    pub async fn exec(self) -> Result<Option<M>, Error> {
        let mut row = if let (Some(sql), Some(param)) =
            (M::FIND_UNIQUE_SQL, self.where_input.primary_key())
        {
            self.client
                .fetch_one_model_static::<M>(sql, vec![param])
                .await?
        } else {
            let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 96);
            builder.push(M::SELECT_ALL_SQL);
            builder.push(" WHERE ");
            self.where_input.push(&mut builder)?;
            builder.push(" LIMIT 1");
            self.client.fetch_one_model::<M>(builder).await?
        };
        if let Some(include) = &self.include
            && let Some(value) = row.take()
        {
            let mut rows = vec![value];
            M::load_includes(self.client, &mut rows, include).await?;
            row = rows.pop();
        }
        Ok(row)
    }

    pub async fn exec_rows(self, columns: &[&'static str]) -> Result<Option<Row>, Error> {
        if columns.is_empty() {
            return Err(Error::InvalidQuery(
                "select needs at least one field".into(),
            ));
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 96);
        builder.push("SELECT ");
        for (index, column) in columns.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(" FROM ");
        builder.push_ident(M::TABLE);
        builder.push(" WHERE ");
        self.where_input.push(&mut builder)?;
        builder.push(" LIMIT 1");
        let (sql, params) = builder.finish();
        let mut rows = self.client.fetch_rows(&sql, params).await?;
        Ok(rows.pop())
    }
}

pub struct Create<'a, M: Model> {
    client: &'a Client,
    data: M::CreateInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> Create<'a, M> {
    pub fn new(client: &'a Client, data: M::CreateInput) -> Self {
        Self {
            client,
            data,
            include: None,
        }
    }

    #[must_use]
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    pub async fn exec(self) -> Result<M, Error> {
        let values = self.data.values()?;
        if values.is_empty() {
            return Err(Error::InvalidQuery("create input has no fields".into()));
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 128);
        builder.push("INSERT INTO ");
        builder.push_ident(M::TABLE);
        builder.push(" (");
        for (index, (column, _)) in values.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(") VALUES (");
        for (index, (_, value)) in values.into_iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_param(value);
        }
        builder.push(") RETURNING ");
        push_columns::<M>(&mut builder);
        let mut row = self
            .client
            .fetch_one_model::<M>(builder)
            .await?
            .ok_or(Error::NotFound)?;
        if let Some(include) = &self.include {
            let mut rows = vec![row];
            M::load_includes(self.client, &mut rows, include).await?;
            row = rows.pop().ok_or(Error::NotFound)?;
        }
        Ok(row)
    }
}

pub struct CreateMany<'a, M: Model> {
    client: &'a Client,
    data: Vec<M::CreateInput>,
}

type RowValues = Vec<(&'static str, Param)>;
type ValueGroups = BTreeMap<Vec<&'static str>, Vec<RowValues>>;

impl<'a, M: Model> CreateMany<'a, M> {
    pub fn new(client: &'a Client, data: Vec<M::CreateInput>) -> Self {
        Self { client, data }
    }

    pub async fn exec(self) -> Result<u64, Error> {
        if self.data.is_empty() {
            return Ok(0);
        }
        // Rows may omit different optional fields, so group them by the
        // columns they actually set and let the database fill the rest.
        let mut groups: ValueGroups = BTreeMap::new();
        for input in &self.data {
            let values = input.values()?;
            if values.is_empty() {
                return Err(Error::InvalidQuery("create input has no fields".into()));
            }
            let columns = values.iter().map(|(column, _)| *column).collect();
            groups.entry(columns).or_default().push(values);
        }

        let mut inserted = 0;
        for (columns, rows) in groups {
            let chunk = chunk_size(self.client.dialect(), columns.len());
            for rows in rows.chunks(chunk) {
                inserted += self.insert_rows(&columns, rows).await?;
            }
        }
        Ok(inserted)
    }

    async fn insert_rows(
        &self,
        columns: &[&'static str],
        rows: &[RowValues],
    ) -> Result<u64, Error> {
        if self.client.dialect() == Dialect::Postgres
            && let Some(builder) = postgres_unnest_insert::<M>(columns, rows)
        {
            return self.client.execute_builder(builder).await;
        }
        let mut builder =
            SqlBuilder::with_capacity(self.client.dialect(), 64 + rows.len() * columns.len() * 8);
        builder.push("INSERT INTO ");
        builder.push_ident(M::TABLE);
        builder.push(" (");
        for (index, column) in columns.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(") VALUES ");
        for (row_index, values) in rows.iter().enumerate() {
            if row_index > 0 {
                builder.push(", ");
            }
            builder.push("(");
            for (index, (_, value)) in values.iter().enumerate() {
                if index > 0 {
                    builder.push(", ");
                }
                builder.push_param(value.clone());
            }
            builder.push(")");
        }
        self.client.execute_builder(builder).await
    }
}

/// Keep one INSERT below the database's bind-parameter ceiling.
fn chunk_size(dialect: Dialect, columns: usize) -> usize {
    let max_params = match dialect {
        Dialect::Postgres => 60_000,
        Dialect::Sqlite => 30_000,
    };
    (max_params / columns.max(1)).clamp(1, 1_000)
}

pub struct Update<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    data: Option<M::UpdateInput>,
    include: Option<M::Include>,
}

impl<'a, M: Model> Update<'a, M> {
    pub fn new(client: &'a Client, where_input: M::WhereUniqueInput) -> Self {
        Self {
            client,
            where_input,
            data: None,
            include: None,
        }
    }

    #[must_use]
    pub fn data(mut self, data: M::UpdateInput) -> Self {
        self.data = Some(data);
        self
    }

    #[must_use]
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    pub async fn exec(self) -> Result<M, Error> {
        let data = self
            .data
            .ok_or_else(|| Error::InvalidQuery("update requires data".into()))?;
        let values = data.values()?;
        if values.is_empty() {
            return Err(Error::InvalidQuery("update input has no fields".into()));
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 128);
        builder.push("UPDATE ");
        builder.push_ident(M::TABLE);
        builder.push(" SET ");
        for (index, (column, value)) in values.into_iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
            builder.push(" = ");
            builder.push_param(value);
        }
        builder.push(" WHERE ");
        self.where_input.push(&mut builder)?;
        builder.push(" RETURNING ");
        push_columns::<M>(&mut builder);
        let mut row = self
            .client
            .fetch_one_model::<M>(builder)
            .await?
            .ok_or(Error::NotFound)?;
        if let Some(include) = &self.include {
            let mut rows = vec![row];
            M::load_includes(self.client, &mut rows, include).await?;
            row = rows.pop().ok_or(Error::NotFound)?;
        }
        Ok(row)
    }
}

pub struct UpdateMany<'a, M: Model> {
    client: &'a Client,
    where_input: Option<M::WhereInput>,
    conditions: Vec<Condition<M>>,
    data: Option<M::UpdateInput>,
}

impl<'a, M: Model> UpdateMany<'a, M> {
    pub fn new(client: &'a Client) -> Self {
        Self {
            client,
            where_input: None,
            conditions: Vec::new(),
            data: None,
        }
    }

    #[must_use]
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.where_input = Some(input);
        self
    }

    #[must_use]
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.conditions.push(condition);
        self
    }

    #[must_use]
    pub fn data(mut self, data: M::UpdateInput) -> Self {
        self.data = Some(data);
        self
    }

    pub async fn exec(self) -> Result<u64, Error> {
        let data = self
            .data
            .ok_or_else(|| Error::InvalidQuery("update_many requires data".into()))?;
        let values = data.values()?;
        if values.is_empty() {
            return Err(Error::InvalidQuery("update input has no fields".into()));
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 128);
        builder.push("UPDATE ");
        builder.push_ident(M::TABLE);
        builder.push(" SET ");
        for (index, (column, value)) in values.into_iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
            builder.push(" = ");
            builder.push_param(value);
        }
        push_filters(&mut builder, self.where_input.as_ref(), &self.conditions)?;
        self.client.execute_builder(builder).await
    }
}

pub struct Delete<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> Delete<'a, M> {
    pub fn new(client: &'a Client, where_input: M::WhereUniqueInput) -> Self {
        Self {
            client,
            where_input,
            include: None,
        }
    }

    #[must_use]
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    pub async fn exec(self) -> Result<M, Error> {
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 96);
        builder.push("DELETE FROM ");
        builder.push_ident(M::TABLE);
        builder.push(" WHERE ");
        self.where_input.push(&mut builder)?;
        builder.push(" RETURNING ");
        push_columns::<M>(&mut builder);
        let mut row = self
            .client
            .fetch_one_model::<M>(builder)
            .await?
            .ok_or(Error::NotFound)?;
        if let Some(include) = &self.include {
            let mut rows = vec![row];
            M::load_includes(self.client, &mut rows, include).await?;
            row = rows.pop().ok_or(Error::NotFound)?;
        }
        Ok(row)
    }
}

pub struct DeleteMany<'a, M: Model> {
    client: &'a Client,
    where_input: Option<M::WhereInput>,
    conditions: Vec<Condition<M>>,
}

impl<'a, M: Model> DeleteMany<'a, M> {
    pub fn new(client: &'a Client) -> Self {
        Self {
            client,
            where_input: None,
            conditions: Vec::new(),
        }
    }

    #[must_use]
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.where_input = Some(input);
        self
    }

    #[must_use]
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.conditions.push(condition);
        self
    }

    pub async fn exec(self) -> Result<u64, Error> {
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 64);
        builder.push("DELETE FROM ");
        builder.push_ident(M::TABLE);
        push_filters(&mut builder, self.where_input.as_ref(), &self.conditions)?;
        self.client.execute_builder(builder).await
    }
}

pub struct Count<'a, M: Model> {
    client: &'a Client,
    where_input: Option<M::WhereInput>,
    conditions: Vec<Condition<M>>,
    take: Option<i64>,
    skip: Option<i64>,
}

impl<'a, M: Model> Count<'a, M> {
    pub fn new(client: &'a Client) -> Self {
        Self {
            client,
            where_input: None,
            conditions: Vec::new(),
            take: None,
            skip: None,
        }
    }

    #[must_use]
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.where_input = Some(input);
        self
    }

    #[must_use]
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.conditions.push(condition);
        self
    }

    #[must_use]
    pub fn take(mut self, value: i64) -> Self {
        self.take = Some(value);
        self
    }

    #[must_use]
    pub fn skip(mut self, value: i64) -> Self {
        self.skip = Some(value);
        self
    }

    pub async fn exec(self) -> Result<i64, Error> {
        if self.take.is_some_and(|take| take < 0) {
            return Err(Error::InvalidQuery(
                "take must be zero or greater; order the query descending instead".into(),
            ));
        }
        if self.where_input.is_none()
            && self.conditions.is_empty()
            && self.take.is_none()
            && self.skip.is_none()
        {
            return self
                .client
                .fetch_one_scalar_i64_static(M::COUNT_SQL, Vec::new())
                .await;
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 64);
        if self.take.is_none() && self.skip.is_none() {
            builder.push("SELECT COUNT(*) FROM ");
            builder.push_ident(M::TABLE);
        } else {
            // Count the rows the slice would return, not the whole table.
            builder.push("SELECT COUNT(*) FROM (SELECT 1 FROM ");
            builder.push_ident(M::TABLE);
        }
        push_filters(&mut builder, self.where_input.as_ref(), &self.conditions)?;
        if let Some(take) = self.take {
            builder.push(" LIMIT ");
            builder.push_param(Param::I64(take));
        }
        if let Some(skip) = self.skip {
            if self.take.is_none() && builder.dialect() == Dialect::Sqlite {
                builder.push(" LIMIT -1");
            }
            builder.push(" OFFSET ");
            builder.push_param(Param::I64(skip));
        }
        if self.take.is_some() || self.skip.is_some() {
            builder.push(") AS \"rusma_count\"");
        }
        self.client.fetch_one_scalar_i64(builder).await
    }
}

pub struct Upsert<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    create: M::CreateInput,
    update: M::UpdateInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> Upsert<'a, M> {
    pub fn new(
        client: &'a Client,
        where_input: M::WhereUniqueInput,
        create: M::CreateInput,
        update: M::UpdateInput,
    ) -> Self {
        Self {
            client,
            where_input,
            create,
            update,
            include: None,
        }
    }

    #[must_use]
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    pub async fn exec(self) -> Result<M, Error> {
        let create_values = self.create.values()?;
        if create_values.is_empty() {
            return Err(Error::InvalidQuery(
                "upsert create input has no fields".into(),
            ));
        }
        let update_values = self.update.values()?;
        if update_values.is_empty() {
            return Err(Error::InvalidQuery(
                "upsert update input has no fields".into(),
            ));
        }
        let conflict_columns = self.where_input.columns()?;
        if conflict_columns.is_empty() {
            return Err(Error::InvalidQuery(
                "upsert requires at least one unique field".into(),
            ));
        }
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 160);
        builder.push("INSERT INTO ");
        builder.push_ident(M::TABLE);
        builder.push(" (");
        for (index, (column, _)) in create_values.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(") VALUES (");
        for (index, (_, value)) in create_values.into_iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_param(value);
        }
        builder.push(") ON CONFLICT (");
        for (index, column) in conflict_columns.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(") DO UPDATE SET ");
        for (index, (column, value)) in update_values.into_iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
            builder.push(" = ");
            builder.push_param(value);
        }
        builder.push(" RETURNING ");
        push_columns::<M>(&mut builder);
        let mut row = self
            .client
            .fetch_one_model::<M>(builder)
            .await?
            .ok_or(Error::NotFound)?;
        if let Some(include) = &self.include {
            let mut rows = vec![row];
            M::load_includes(self.client, &mut rows, include).await?;
            row = rows.pop().ok_or(Error::NotFound)?;
        }
        Ok(row)
    }
}
