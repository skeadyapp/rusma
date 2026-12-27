//! Model traits and the query builders generated delegates return.
//!
//! Generated code committed to user repositories implements these traits. New
//! trait items get default implementations so existing generated modules keep
//! compiling after a runtime upgrade.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;

use rusma_sql::{Dialect, Param, SqlBuilder};

use crate::client::Client;
use crate::error::Error;
use crate::query::Condition;
use crate::row::Row;

/// Filter input for a model, generated as `*WhereInput`.
pub trait WhereInput: Default + Send + Sync {
    /// Push conditions. Returns true when at least one condition was added.
    fn push(&self, builder: &mut SqlBuilder) -> Result<bool, Error>;
}

/// Unique lookup input for a model, generated as `*WhereUniqueInput`.
pub trait WhereUnique: Send + Sync {
    /// Append the lookup SQL and parameters.
    fn push(&self, builder: &mut SqlBuilder) -> Result<(), Error>;
    /// Return the database columns selected by this lookup.
    fn columns(&self) -> Result<Vec<&'static str>, Error>;

    /// Return the primary key value when the input contains exactly the
    /// primary key and nothing else. This enables the constant-SQL fast path.
    fn primary_key(&self) -> Option<Param> {
        None
    }
}

/// Ordering input for a model, generated as `*OrderByInput`.
pub trait OrderBy: Send + Sync {
    /// Append `ORDER BY` terms.
    fn push(&self, builder: &mut SqlBuilder) -> Result<(), Error>;
}

/// Insert data for a model, generated as `*CreateInput`.
pub trait CreateInput: Send + Sync {
    /// Insertable columns in bind order.
    const COLUMNS: &'static [&'static str];

    /// Bitmask over [`Self::COLUMNS`] for the fields this input binds.
    fn mask(&self) -> u128;

    /// Push one parameter for every set bit, in `COLUMNS` order. The input is
    /// consumed so owned fields move into the parameters.
    fn push_values(self, out: &mut Vec<Param>);
}

/// Update data for a model, generated as `*UpdateInput`.
pub trait UpdateInput: Send + Sync {
    /// Return the set columns and bound values for this update.
    fn values(self) -> Result<Vec<(&'static str, Param)>, Error>;
}

/// Relation include selection for a model, generated as `*Include`.
pub trait Include: Default + Send + Sync {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
/// Sort direction.
pub enum SortOrder {
    /// Ascending order.
    Asc,
    /// Descending order.
    Desc,
}

impl SortOrder {
    /// Return the SQL keyword including its leading space.
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::Asc => " ASC",
            Self::Desc => " DESC",
        }
    }
}

/// A generated model struct that knows its table, columns, and SQL.
pub trait Model: Sized + Send + Sync + 'static {
    /// Quoted database table name.
    const TABLE: &'static str;
    /// Column names in SELECT order.
    const COLUMNS: &'static [&'static str];
    /// Columns stored as PostgreSQL enum types. Reads cast them to `text`
    /// because the runtime decodes enums as strings.
    const TEXT_COLUMNS: &'static [&'static str] = &[];
    /// SQL selecting every column for an unfiltered query.
    const SELECT_ALL_SQL: &'static str;
    /// Prebuilt SQL for a primary-key lookup, when one is available.
    const FIND_UNIQUE_SQL: Option<&'static str>;
    /// SQL counting rows in the table.
    const COUNT_SQL: &'static str;

    /// Generated filter input type.
    type WhereInput: WhereInput;
    /// Generated unique lookup input type.
    type WhereUniqueInput: WhereUnique;
    /// Generated ordering input type.
    type OrderByInput: OrderBy;
    /// Generated include selection type.
    type Include: Include;
    /// Generated create input type.
    type CreateInput: CreateInput;
    /// Generated update input type.
    type UpdateInput: UpdateInput;

    /// Decode one row as this model.
    fn from_row(row: &Row) -> Result<Self, Error>;

    /// Load included relations into the rows.
    fn load_includes<'a>(
        client: &'a Client,
        rows: &'a mut [Self],
        include: &'a Self::Include,
    ) -> Pin<Box<dyn Future<Output = Result<(), Error>> + Send + 'a>>;
}

/// Build a single PostgreSQL `INSERT ... SELECT * FROM UNNEST(...)` statement.
///
/// This turns 1,000 rows into one statement with one array parameter per
/// column instead of thousands of scalar bind parameters. The caller falls
/// back to the portable multi-row INSERT when a column has NULLs or mixed
/// types.
fn postgres_unnest_insert<M: Model>(
    columns: &[&'static str],
    per_column: Vec<Vec<Param>>,
) -> SqlBuilder {
    let mut builder =
        SqlBuilder::with_param_capacity(Dialect::Postgres, 64 + columns.len() * 16, columns.len());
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
    for (index, values) in per_column.into_iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        let cast = values
            .first()
            .and_then(rusma_sql::array_cast)
            .expect("checked by the caller");
        let array = rusma_sql::into_array_param(values).expect("checked by the caller");
        builder.push_param(array);
        builder.push("::");
        builder.push(cast);
    }
    builder.push(")");
    builder
}

/// The columns selected by a `CreateInput` mask, in bind order.
fn columns_for<C: CreateInput>(mask: u128) -> Vec<&'static str> {
    C::COLUMNS
        .iter()
        .enumerate()
        .filter(|(index, _)| mask & (1u128 << index) != 0)
        .map(|(_, column)| *column)
        .collect()
}

/// Push one selected column, casting PostgreSQL enum columns to `text` so the
/// runtime can decode them as strings.
fn push_select_column<M: Model>(builder: &mut SqlBuilder, column: &'static str) {
    builder.push_ident(column);
    if builder.dialect() == Dialect::Postgres && M::TEXT_COLUMNS.contains(&column) {
        builder.push("::text AS ");
        builder.push_ident(column);
    }
}

/// Append the model select list, casting PostgreSQL enum columns to text.
pub fn push_columns<M: Model>(builder: &mut SqlBuilder) {
    for (index, column) in M::COLUMNS.iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        push_select_column::<M>(builder, column);
    }
}

fn push_filters<M, W: WhereInput>(
    builder: &mut SqlBuilder,
    where_input: Option<&W>,
    conditions: Vec<Condition<M>>,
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

/// `find_many` query builder for model `M`.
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
    /// Create a find-many builder for `client`.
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
    /// Add a generated `WhereInput` filter.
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
    /// Add ordering input.
    pub fn order_by<I: Into<M::OrderByInput>>(mut self, input: I) -> Self {
        self.order_by.push(input.into());
        self
    }

    #[must_use]
    /// Limit the number of returned rows.
    pub fn take(mut self, value: i64) -> Self {
        self.take = Some(value);
        self
    }

    #[must_use]
    /// Skip the first rows.
    pub fn skip(mut self, value: i64) -> Self {
        self.skip = Some(value);
        self
    }

    #[must_use]
    /// Load a relation for the returned rows.
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    /// Execute and return all matching rows.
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
        push_filters(&mut builder, self.where_input.as_ref(), self.conditions)?;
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
            push_select_column::<M>(&mut builder, column);
        }
        builder.push(" FROM ");
        builder.push_ident(M::TABLE);
        push_filters(&mut builder, self.where_input.as_ref(), self.conditions)?;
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

/// `find_first` query builder returning at most one row.
pub struct FindFirst<'a, M: Model> {
    inner: FindMany<'a, M>,
}

impl<'a, M: Model> FindFirst<'a, M> {
    /// Create a find-first builder for `client`.
    pub fn new(client: &'a Client) -> Self {
        Self {
            inner: FindMany::new(client),
        }
    }

    #[must_use]
    /// Add a generated `WhereInput` filter.
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.inner.where_input = Some(input);
        self
    }

    #[must_use]
    /// Add a column condition. Multiple filters are combined with AND.
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.inner.conditions.push(condition);
        self
    }

    #[must_use]
    /// Add ordering input.
    pub fn order_by<I: Into<M::OrderByInput>>(mut self, input: I) -> Self {
        self.inner.order_by.push(input.into());
        self
    }

    #[must_use]
    /// Skip the first rows.
    pub fn skip(mut self, value: i64) -> Self {
        self.inner.skip = Some(value);
        self
    }

    #[must_use]
    /// Load a relation for the returned rows.
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.inner.include = Some(input.into());
        self
    }

    /// Execute and return the first matching row.
    pub async fn exec(mut self) -> Result<Option<M>, Error> {
        self.inner.take = Some(1);
        let mut rows = self.inner.exec().await?;
        Ok(rows.pop())
    }

    /// Execute and return selected columns as raw rows.
    pub async fn exec_rows(mut self, columns: &[&'static str]) -> Result<Option<Row>, Error> {
        self.inner.take = Some(1);
        let mut rows = self.inner.exec_rows(columns).await?;
        Ok(rows.pop())
    }
}

/// `find_unique` query builder using a unique criterion.
pub struct FindUnique<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> FindUnique<'a, M> {
    /// Create a find-unique builder for `client`.
    pub fn new(client: &'a Client, input: M::WhereUniqueInput) -> Self {
        Self {
            client,
            where_input: input,
            include: None,
        }
    }

    #[must_use]
    /// Load a relation for the returned rows.
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    /// Execute and return the matching row.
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

    /// Execute and return selected columns as raw rows.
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
            push_select_column::<M>(&mut builder, column);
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

/// `create` builder for one row.
pub struct Create<'a, M: Model> {
    client: &'a Client,
    data: M::CreateInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> Create<'a, M> {
    /// Create an insert builder for `client`.
    pub fn new(client: &'a Client, data: M::CreateInput) -> Self {
        Self {
            client,
            data,
            include: None,
        }
    }

    #[must_use]
    /// Load a relation for the returned rows.
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    /// Execute and return the created row.
    pub async fn exec(self) -> Result<M, Error> {
        let columns = columns_for::<M::CreateInput>(self.data.mask());
        if columns.is_empty() {
            return Err(Error::InvalidQuery("create input has no fields".into()));
        }
        let mut values = Vec::with_capacity(columns.len());
        self.data.push_values(&mut values);
        let mut builder =
            SqlBuilder::with_param_capacity(self.client.dialect(), 128, columns.len());
        builder.push("INSERT INTO ");
        builder.push_ident(M::TABLE);
        builder.push(" (");
        for (index, column) in columns.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(") VALUES (");
        for (index, value) in values.into_iter().enumerate() {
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

/// `create_many` builder for multiple rows.
pub struct CreateMany<'a, M: Model> {
    client: &'a Client,
    data: Vec<M::CreateInput>,
}

impl<'a, M: Model> CreateMany<'a, M> {
    /// Create a multi-row insert builder for `client`.
    pub fn new(client: &'a Client, data: Vec<M::CreateInput>) -> Self {
        Self { client, data }
    }

    /// Insert every row. A batch that needs more than one statement runs in a
    /// transaction, so a failure in the second statement does not leave the
    /// first one committed. A client that already owns a transaction or a
    /// dedicated connection is left alone: the caller controls atomicity there.
    pub async fn exec(self) -> Result<u64, Error> {
        if self.data.is_empty() {
            return Ok(0);
        }
        // Rows may omit different optional fields, so group them by the
        // columns they actually set and let the database fill the rest.
        let mut grouped: BTreeMap<u128, Vec<M::CreateInput>> = BTreeMap::new();
        for input in self.data {
            let mask = input.mask();
            if mask == 0 {
                return Err(Error::InvalidQuery("create input has no fields".into()));
            }
            grouped.entry(mask).or_default().push(input);
        }
        let groups: Vec<(Vec<&'static str>, Vec<M::CreateInput>)> = grouped
            .into_iter()
            .map(|(mask, rows)| (columns_for::<M::CreateInput>(mask), rows))
            .collect();

        let dialect = self.client.dialect();
        let statements: usize = groups
            .iter()
            .map(|(columns, rows)| rows.len().div_ceil(chunk_size(dialect, columns.len())))
            .sum();

        if statements <= 1 || self.client.is_transaction() || self.client.is_dedicated() {
            let mut inserted = 0;
            for (columns, rows) in groups {
                inserted += insert_chunked::<M>(self.client, &columns, rows).await?;
            }
            return Ok(inserted);
        }

        let transaction = self.client.begin().await?;
        let mut inserted = 0;
        for (columns, rows) in groups {
            inserted += insert_chunked::<M>(&transaction, &columns, rows).await?;
        }
        transaction.commit().await?;
        Ok(inserted)
    }
}

async fn insert_chunked<M: Model>(
    client: &Client,
    columns: &[&'static str],
    mut rows: Vec<M::CreateInput>,
) -> Result<u64, Error> {
    let chunk = chunk_size(client.dialect(), columns.len());
    let mut inserted = 0;
    while !rows.is_empty() {
        // The common case is one statement, so hand the rows over whole
        // instead of copying the tail into a new vector.
        if rows.len() <= chunk {
            inserted += insert_rows::<M>(client, columns, rows).await?;
            break;
        }
        let rest = rows.split_off(chunk);
        inserted += insert_rows::<M>(client, columns, rows).await?;
        rows = rest;
    }
    Ok(inserted)
}

/// Gather one parameter vec per column. One `row_params` buffer is reused for
/// every row, so a batch does not allocate per input.
fn collect_columns<M: Model>(columns: usize, rows: Vec<M::CreateInput>) -> Vec<Vec<Param>> {
    let mut per_column: Vec<Vec<Param>> = (0..columns)
        .map(|_| Vec::with_capacity(rows.len()))
        .collect();
    let mut row_params = Vec::with_capacity(columns);
    for input in rows {
        row_params.clear();
        input.push_values(&mut row_params);
        debug_assert_eq!(row_params.len(), columns);
        for (index, param) in row_params.drain(..).enumerate() {
            per_column[index].push(param);
        }
    }
    per_column
}

async fn insert_rows<M: Model>(
    client: &Client,
    columns: &[&'static str],
    rows: Vec<M::CreateInput>,
) -> Result<u64, Error> {
    let row_count = rows.len();
    let sql_capacity = 64 + row_count * columns.len() * 8;
    let param_capacity = row_count * columns.len();

    if client.dialect() == Dialect::Postgres {
        let per_column = collect_columns::<M>(columns.len(), rows);
        if per_column
            .iter()
            .all(|values| rusma_sql::array_ready(values))
        {
            let builder = postgres_unnest_insert::<M>(columns, per_column);
            return client.execute_builder(builder).await;
        }
        return execute_values::<M>(
            client,
            columns,
            per_column,
            row_count,
            sql_capacity,
            param_capacity,
        )
        .await;
    }

    // SQLite binds scalar parameters, so build the statement in one pass with
    // a single reused row buffer instead of staging a per-column copy.
    let mut builder =
        SqlBuilder::with_param_capacity(client.dialect(), sql_capacity, param_capacity);
    push_insert_head::<M>(&mut builder, columns);
    builder.push(" VALUES ");
    let mut row_params = Vec::with_capacity(columns.len());
    for (row_index, input) in rows.into_iter().enumerate() {
        if row_index > 0 {
            builder.push(", ");
        }
        row_params.clear();
        input.push_values(&mut row_params);
        debug_assert_eq!(row_params.len(), columns.len());
        builder.push("(");
        for (index, value) in row_params.drain(..).enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_param(value);
        }
        builder.push(")");
    }
    client.execute_builder(builder).await
}

fn push_insert_head<M: Model>(builder: &mut SqlBuilder, columns: &[&'static str]) {
    builder.push("INSERT INTO ");
    builder.push_ident(M::TABLE);
    builder.push(" (");
    for (index, column) in columns.iter().enumerate() {
        if index > 0 {
            builder.push(", ");
        }
        builder.push_ident(column);
    }
    builder.push(")");
}

async fn execute_values<M: Model>(
    client: &Client,
    columns: &[&'static str],
    per_column: Vec<Vec<Param>>,
    row_count: usize,
    sql_capacity: usize,
    param_capacity: usize,
) -> Result<u64, Error> {
    let mut builder =
        SqlBuilder::with_param_capacity(client.dialect(), sql_capacity, param_capacity);
    push_insert_head::<M>(&mut builder, columns);
    builder.push(" VALUES ");
    let mut column_params = per_column
        .into_iter()
        .map(Vec::into_iter)
        .collect::<Vec<_>>();
    for row_index in 0..row_count {
        if row_index > 0 {
            builder.push(", ");
        }
        builder.push("(");
        for (index, values) in column_params.iter_mut().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_param(values.next().expect("one value per column"));
        }
        builder.push(")");
    }
    client.execute_builder(builder).await
}

/// Keep one INSERT below the database's bind-parameter ceiling.
fn chunk_size(dialect: Dialect, columns: usize) -> usize {
    let max_params = match dialect {
        Dialect::Postgres => 60_000,
        Dialect::Sqlite => 30_000,
        _ => 30_000,
    };
    (max_params / columns.max(1)).clamp(1, 1_000)
}

/// `update` builder for one row selected by a unique criterion.
pub struct Update<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    data: Option<M::UpdateInput>,
    include: Option<M::Include>,
}

impl<'a, M: Model> Update<'a, M> {
    /// Create an update builder for `client`.
    pub fn new(client: &'a Client, where_input: M::WhereUniqueInput) -> Self {
        Self {
            client,
            where_input,
            data: None,
            include: None,
        }
    }

    #[must_use]
    /// Set update fields.
    pub fn data(mut self, data: M::UpdateInput) -> Self {
        self.data = Some(data);
        self
    }

    #[must_use]
    /// Load a relation for the returned rows.
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    /// Execute and return the updated row.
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

/// `update_many` builder for rows matching filters.
pub struct UpdateMany<'a, M: Model> {
    client: &'a Client,
    where_input: Option<M::WhereInput>,
    conditions: Vec<Condition<M>>,
    data: Option<M::UpdateInput>,
}

impl<'a, M: Model> UpdateMany<'a, M> {
    /// Create a filtered update builder for `client`.
    pub fn new(client: &'a Client) -> Self {
        Self {
            client,
            where_input: None,
            conditions: Vec::new(),
            data: None,
        }
    }

    #[must_use]
    /// Add a generated `WhereInput` filter.
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.where_input = Some(input);
        self
    }

    #[must_use]
    /// Add a column condition. Multiple filters are combined with AND.
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.conditions.push(condition);
        self
    }

    #[must_use]
    /// Set update fields.
    pub fn data(mut self, data: M::UpdateInput) -> Self {
        self.data = Some(data);
        self
    }

    /// Execute and return the number of updated rows.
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
        push_filters(&mut builder, self.where_input.as_ref(), self.conditions)?;
        self.client.execute_builder(builder).await
    }
}

/// `delete` builder for one row selected by a unique criterion.
pub struct Delete<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> Delete<'a, M> {
    /// Create a delete builder for `client`.
    pub fn new(client: &'a Client, where_input: M::WhereUniqueInput) -> Self {
        Self {
            client,
            where_input,
            include: None,
        }
    }

    #[must_use]
    /// Load a relation for the returned rows.
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    /// Execute and return the deleted row.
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

/// `delete_many` builder for rows matching filters.
pub struct DeleteMany<'a, M: Model> {
    client: &'a Client,
    where_input: Option<M::WhereInput>,
    conditions: Vec<Condition<M>>,
}

impl<'a, M: Model> DeleteMany<'a, M> {
    /// Create a filtered delete builder for `client`.
    pub fn new(client: &'a Client) -> Self {
        Self {
            client,
            where_input: None,
            conditions: Vec::new(),
        }
    }

    #[must_use]
    /// Add a generated `WhereInput` filter.
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.where_input = Some(input);
        self
    }

    #[must_use]
    /// Add a column condition. Multiple filters are combined with AND.
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.conditions.push(condition);
        self
    }

    /// Execute and return the number of deleted rows.
    pub async fn exec(self) -> Result<u64, Error> {
        let mut builder = SqlBuilder::with_capacity(self.client.dialect(), 64);
        builder.push("DELETE FROM ");
        builder.push_ident(M::TABLE);
        push_filters(&mut builder, self.where_input.as_ref(), self.conditions)?;
        self.client.execute_builder(builder).await
    }
}

/// `count` builder.
pub struct Count<'a, M: Model> {
    client: &'a Client,
    where_input: Option<M::WhereInput>,
    conditions: Vec<Condition<M>>,
    take: Option<i64>,
    skip: Option<i64>,
}

impl<'a, M: Model> Count<'a, M> {
    /// Create a count builder for `client`.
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
    /// Add a generated `WhereInput` filter.
    pub fn where_(mut self, input: M::WhereInput) -> Self {
        self.where_input = Some(input);
        self
    }

    #[must_use]
    /// Add a column condition. Multiple filters are combined with AND.
    pub fn filter(mut self, condition: Condition<M>) -> Self {
        self.conditions.push(condition);
        self
    }

    #[must_use]
    /// Limit the number of returned rows.
    pub fn take(mut self, value: i64) -> Self {
        self.take = Some(value);
        self
    }

    #[must_use]
    /// Skip the first rows.
    pub fn skip(mut self, value: i64) -> Self {
        self.skip = Some(value);
        self
    }

    /// Execute and return the number of matching rows after slicing.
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
        push_filters(&mut builder, self.where_input.as_ref(), self.conditions)?;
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

/// `upsert` builder that creates when the unique lookup misses.
pub struct Upsert<'a, M: Model> {
    client: &'a Client,
    where_input: M::WhereUniqueInput,
    create: M::CreateInput,
    update: M::UpdateInput,
    include: Option<M::Include>,
}

impl<'a, M: Model> Upsert<'a, M> {
    /// Create an upsert builder from a unique lookup, create data, and update data.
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
    /// Load a relation for the returned rows.
    pub fn include<I: Into<M::Include>>(mut self, input: I) -> Self {
        self.include = Some(input.into());
        self
    }

    /// Execute the upsert and return the stored row.
    pub async fn exec(self) -> Result<M, Error> {
        let create_columns = columns_for::<M::CreateInput>(self.create.mask());
        if create_columns.is_empty() {
            return Err(Error::InvalidQuery(
                "upsert create input has no fields".into(),
            ));
        }
        let mut create_values = Vec::with_capacity(create_columns.len());
        self.create.push_values(&mut create_values);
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
        let params = create_values.len() + update_values.len();
        let mut builder = SqlBuilder::with_param_capacity(self.client.dialect(), 160, params);
        builder.push("INSERT INTO ");
        builder.push_ident(M::TABLE);
        builder.push(" (");
        for (index, column) in create_columns.iter().enumerate() {
            if index > 0 {
                builder.push(", ");
            }
            builder.push_ident(column);
        }
        builder.push(") VALUES (");
        for (index, value) in create_values.into_iter().enumerate() {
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
