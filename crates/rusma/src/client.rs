//! Connection handling, query execution and transactions.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;
use sqlx::AssertSqlSafe;
use sqlx::postgres::{
    PgArguments, PgConnectOptions, PgPool, PgPoolOptions, PgSslMode as SqlxPgSslMode,
};
use sqlx::query::Query;
use sqlx::sqlite::{
    SqliteConnectOptions, SqliteJournalMode, SqlitePool, SqlitePoolOptions,
    SqliteSynchronous as SqlxSynchronous,
};
use sqlx::{Connection as _, Postgres, Sqlite};
use tokio::sync::Mutex;
use uuid::Uuid;

use rusma_sql::{Dialect, NullType, Param, SqlBuilder};

use crate::error::Error;
use crate::model::Model;
use crate::row::{FromRusmaRow, Row};

pub(crate) enum Conn {
    Postgres(PgPool),
    Sqlite(SqlitePool),
    PostgresTx(Mutex<Option<sqlx::Transaction<'static, Postgres>>>),
    SqliteTx(Mutex<Option<sqlx::Transaction<'static, Sqlite>>>),
    PostgresHeld(Mutex<Option<sqlx::pool::PoolConnection<Postgres>>>),
    SqliteHeld(Mutex<Option<sqlx::pool::PoolConnection<Sqlite>>>),
}

#[derive(Clone)]
/// Database client backed by a SQLite or PostgreSQL connection pool.
pub struct Client {
    pub(crate) conn: Arc<Conn>,
}

impl AsRef<Client> for Client {
    fn as_ref(&self) -> &Client {
        self
    }
}

/// PostgreSQL's `sslmode`, matching libpq.
///
/// Verify the server certificate with [`PgSslMode::VerifyFull`] when the
/// database is remote: `Require` encrypts the connection but does not check
/// the certificate or host name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PgSslMode {
    /// Disable TLS.
    Disable,
    /// Try TLS and fall back to plaintext.
    Allow,
    /// Prefer TLS and fall back to plaintext.
    Prefer,
    /// Require TLS without verifying the certificate.
    Require,
    /// Require TLS and verify the certificate authority.
    VerifyCa,
    /// Require TLS and verify the certificate and host name.
    VerifyFull,
}

impl PgSslMode {
    /// Return the libpq `sslmode` name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Disable => "disable",
            Self::Allow => "allow",
            Self::Prefer => "prefer",
            Self::Require => "require",
            Self::VerifyCa => "verify-ca",
            Self::VerifyFull => "verify-full",
        }
    }

    fn into_sqlx(self) -> SqlxPgSslMode {
        match self {
            Self::Disable => SqlxPgSslMode::Disable,
            Self::Allow => SqlxPgSslMode::Allow,
            Self::Prefer => SqlxPgSslMode::Prefer,
            Self::Require => SqlxPgSslMode::Require,
            Self::VerifyCa => SqlxPgSslMode::VerifyCa,
            Self::VerifyFull => SqlxPgSslMode::VerifyFull,
        }
    }
}

impl FromStr for PgSslMode {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().replace('_', "-").as_str() {
            "disable" => Ok(Self::Disable),
            "allow" => Ok(Self::Allow),
            "prefer" => Ok(Self::Prefer),
            "require" => Ok(Self::Require),
            "verify-ca" => Ok(Self::VerifyCa),
            "verify-full" => Ok(Self::VerifyFull),
            other => Err(format!(
                "invalid sslmode `{other}`; use disable, allow, prefer, require, verify-ca or verify-full"
            )),
        }
    }
}

/// SQLite's `PRAGMA synchronous` level.
///
/// `Full` is the durable default. `Normal` is the usual production pairing
/// with WAL: commits survive a process crash, and only a power failure can
/// lose the last transactions, at a large write-throughput gain. `Off` can
/// corrupt the database on power loss or an OS crash; use it only for
/// disposable data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum SqliteSynchronous {
    #[default]
    /// Durable commits; the default.
    Full,
    /// Faster WAL commits; a power loss can drop the last transactions.
    Normal,
    /// Skip syncs; a crash or power loss can corrupt the database.
    Off,
}

/// Pool tuning. The defaults keep the per-query round trip low and still
/// replace connections that died while idle.
///
/// The struct is non-exhaustive; build it from [`ClientOptions::default`] or
/// [`ClientOptions::new`] and the `with_*` methods so new settings can be
/// added in a minor release.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ClientOptions {
    /// Maximum connections in the pool. In-memory SQLite always uses one.
    pub max_connections: u32,
    /// Maximum time to wait for a pooled connection.
    pub acquire_timeout: Duration,
    /// Ping a connection on every checkout. Off by default.
    pub test_before_acquire: bool,
    /// Ping a pooled connection only after it has been idle this long.
    pub idle_ping_after: Duration,
    /// SQLite `PRAGMA synchronous` level for file databases.
    pub sqlite_synchronous: SqliteSynchronous,
    /// SQLite busy timeout applied to every pooled connection.
    pub sqlite_busy_timeout: Duration,
    /// Open SQLite without write access or schema side effects.
    pub sqlite_read_only: bool,
    /// Override `sslmode` from the connection URL.
    pub pg_ssl_mode: Option<PgSslMode>,
    /// PEM file with the root certificate used to verify the server.
    pub pg_ssl_root_cert: Option<PathBuf>,
}

impl Default for ClientOptions {
    fn default() -> Self {
        Self {
            max_connections: 10,
            acquire_timeout: Duration::from_secs(30),
            test_before_acquire: false,
            idle_ping_after: Duration::from_secs(60),
            sqlite_synchronous: SqliteSynchronous::Full,
            sqlite_busy_timeout: Duration::from_secs(5),
            sqlite_read_only: false,
            pg_ssl_mode: None,
            pg_ssl_root_cert: None,
        }
    }
}

impl ClientOptions {
    /// Create options with the default pool settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the maximum number of pooled connections.
    pub fn with_max_connections(mut self, value: u32) -> Self {
        self.max_connections = value;
        self
    }

    /// Set the timeout for acquiring a pooled connection.
    pub fn with_acquire_timeout(mut self, value: Duration) -> Self {
        self.acquire_timeout = value;
        self
    }

    /// Enable or disable connection health checks on every checkout.
    pub fn with_test_before_acquire(mut self, value: bool) -> Self {
        self.test_before_acquire = value;
        self
    }

    /// Set how long an idle connection may sit before the next checkout pings it.
    pub fn with_idle_ping_after(mut self, value: Duration) -> Self {
        self.idle_ping_after = value;
        self
    }

    /// Set the SQLite synchronous mode.
    pub fn with_sqlite_synchronous(mut self, value: SqliteSynchronous) -> Self {
        self.sqlite_synchronous = value;
        self
    }

    /// Set how long SQLite waits for a locked database before returning an
    /// error. The default is five seconds.
    pub fn with_sqlite_busy_timeout(mut self, value: Duration) -> Self {
        self.sqlite_busy_timeout = value;
        self
    }

    /// Open SQLite databases without write access.
    pub fn with_sqlite_read_only(mut self, value: bool) -> Self {
        self.sqlite_read_only = value;
        self
    }

    /// Override PostgreSQL `sslmode` from the connection URL.
    pub fn with_pg_ssl_mode(mut self, value: Option<PgSslMode>) -> Self {
        self.pg_ssl_mode = value;
        self
    }

    /// Set the PEM root certificate used to verify PostgreSQL TLS.
    pub fn with_pg_ssl_root_cert(mut self, value: Option<PathBuf>) -> Self {
        self.pg_ssl_root_cert = value;
        self
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("dialect", &self.dialect())
            .finish_non_exhaustive()
    }
}

impl Client {
    /// Connect using the default pool options.
    pub async fn connect(url: &str) -> Result<Self, Error> {
        Self::connect_with(url, ClientOptions::default()).await
    }

    /// Connect using the given pool options.
    pub async fn connect_with(url: &str, options: ClientOptions) -> Result<Self, Error> {
        let url = url.trim();
        if url.is_empty() {
            return Err(Error::Config("DATABASE_URL is empty".into()));
        }
        if url.starts_with("postgres://") || url.starts_with("postgresql://") {
            let mut pool_options = PgPoolOptions::new()
                .max_connections(options.max_connections)
                .acquire_timeout(options.acquire_timeout)
                // sqlx pings a connection on every acquire by default. That
                // adds a full round trip to every query. Check only after a
                // long idle period instead.
                .test_before_acquire(options.test_before_acquire);
            if !options.test_before_acquire {
                let idle_after = options.idle_ping_after;
                pool_options = pool_options.before_acquire(move |connection, metadata| {
                    Box::pin(async move {
                        if metadata.idle_for > idle_after {
                            connection.ping().await?;
                        }
                        Ok(true)
                    })
                });
            }
            let pool = if options.pg_ssl_mode.is_some() || options.pg_ssl_root_cert.is_some() {
                let mut connect_options = PgConnectOptions::from_str(url)
                    .map_err(|_| Error::Config("invalid PostgreSQL URL".into()))?;
                if let Some(mode) = options.pg_ssl_mode {
                    connect_options = connect_options.ssl_mode(mode.into_sqlx());
                }
                if let Some(cert) = options.pg_ssl_root_cert.as_deref() {
                    connect_options = connect_options.ssl_root_cert(Path::new(cert));
                }
                pool_options
                    .connect_with(connect_options)
                    .await
                    .map_err(Error::from_sqlx)?
            } else {
                pool_options.connect(url).await.map_err(Error::from_sqlx)?
            };
            return Ok(Self {
                conn: Arc::new(Conn::Postgres(pool)),
            });
        }
        if is_sqlite_url(url) {
            let memory = is_memory_sqlite(url);
            // A read-only open cannot switch the journal mode: the pragma
            // needs to write to the database file.
            let read_only = options.sqlite_read_only || is_read_only_sqlite(url);
            let mut connect_options = SqliteConnectOptions::from_str(url)
                .map_err(|error| Error::Config(format!("invalid SQLite URL: {error}")))?
                .create_if_missing(!read_only)
                .foreign_keys(true)
                .busy_timeout(options.sqlite_busy_timeout);
            if !memory && !read_only {
                connect_options = connect_options
                    .journal_mode(SqliteJournalMode::Wal)
                    .synchronous(match options.sqlite_synchronous {
                        SqliteSynchronous::Full => SqlxSynchronous::Full,
                        SqliteSynchronous::Normal => SqlxSynchronous::Normal,
                        SqliteSynchronous::Off => SqlxSynchronous::Off,
                    });
            }
            let max_connections = if memory { 1 } else { options.max_connections };
            let pool = SqlitePoolOptions::new()
                .max_connections(max_connections)
                .acquire_timeout(options.acquire_timeout)
                .test_before_acquire(options.test_before_acquire)
                .connect_with(connect_options)
                .await
                .map_err(Error::from_sqlx)?;
            return Ok(Self {
                conn: Arc::new(Conn::Sqlite(pool)),
            });
        }
        let scheme = url
            .split_once("://")
            .map_or("unknown", |(scheme, _)| scheme);
        Err(Error::Config(format!(
            "unsupported database URL scheme `{scheme}`; expected postgres://, postgresql:// or sqlite:"
        )))
    }

    /// Close the underlying connection pool.
    ///
    /// Clones share one pool, so closing any clone makes every clone unusable
    /// and later queries fail. This waits until running queries, transactions,
    /// and connections checked out with [`Client::connection`] finish or are
    /// dropped. Stop a workspace's background work first, then await this with
    /// a timeout when switching workspaces. Dropping the last clone also closes
    /// the pool, but an explicit close releases file locks promptly on Windows.
    ///
    /// Calling this on a transaction or dedicated-connection client does
    /// nothing; finish or drop that client so the pool can close.
    pub async fn close(&self) {
        match &*self.conn {
            Conn::Postgres(pool) => pool.close().await,
            Conn::Sqlite(pool) => pool.close().await,
            _ => {}
        }
    }

    /// Return the SQL dialect of the connected database.
    pub fn dialect(&self) -> Dialect {
        match &*self.conn {
            Conn::Postgres(_) | Conn::PostgresTx(_) | Conn::PostgresHeld(_) => Dialect::Postgres,
            Conn::Sqlite(_) | Conn::SqliteTx(_) | Conn::SqliteHeld(_) => Dialect::Sqlite,
        }
    }

    /// Check out one connection and keep it for the lifetime of the returned
    /// client. This avoids the pool checkout cost on every query for
    /// sequential workloads. Concurrent uses of the returned client serialize
    /// on the held connection.
    pub async fn connection(&self) -> Result<Client, Error> {
        match &*self.conn {
            Conn::Postgres(pool) => {
                let connection = pool.acquire().await.map_err(Error::from_sqlx)?;
                Ok(Self {
                    conn: Arc::new(Conn::PostgresHeld(Mutex::new(Some(connection)))),
                })
            }
            Conn::Sqlite(pool) => {
                let connection = pool.acquire().await.map_err(Error::from_sqlx)?;
                Ok(Self {
                    conn: Arc::new(Conn::SqliteHeld(Mutex::new(Some(connection)))),
                })
            }
            _ => Err(Error::InvalidQuery(
                "this client already owns a dedicated connection".into(),
            )),
        }
    }

    /// Return whether this client is a transaction.
    pub fn is_transaction(&self) -> bool {
        matches!(&*self.conn, Conn::PostgresTx(_) | Conn::SqliteTx(_))
    }

    /// Return whether this client owns a single checked-out connection.
    pub fn is_dedicated(&self) -> bool {
        matches!(&*self.conn, Conn::PostgresHeld(_) | Conn::SqliteHeld(_))
    }

    /// Begin a transaction. Nested transactions are not supported.
    pub async fn begin(&self) -> Result<Transaction, Error> {
        let conn = match &*self.conn {
            Conn::Postgres(pool) => Conn::PostgresTx(Mutex::new(Some(
                pool.begin().await.map_err(Error::from_sqlx)?,
            ))),
            Conn::Sqlite(pool) => Conn::SqliteTx(Mutex::new(Some(
                pool.begin().await.map_err(Error::from_sqlx)?,
            ))),
            _ => {
                return Err(Error::InvalidQuery(
                    "nested transactions are not supported".into(),
                ));
            }
        };
        Ok(Transaction {
            client: Self {
                conn: Arc::new(conn),
            },
        })
    }

    pub(crate) async fn begin_migration(&self) -> Result<Transaction, Error> {
        let conn = match &*self.conn {
            Conn::Postgres(pool) => Conn::PostgresTx(Mutex::new(Some(
                pool.begin().await.map_err(Error::from_sqlx)?,
            ))),
            Conn::Sqlite(pool) => {
                let transaction = pool
                    .begin_with(AssertSqlSafe("BEGIN IMMEDIATE".to_string()))
                    .await
                    .map_err(Error::from_sqlx)?;
                Conn::SqliteTx(Mutex::new(Some(transaction)))
            }
            _ => {
                return Err(Error::InvalidQuery(
                    "nested transactions are not supported".into(),
                ));
            }
        };
        Ok(Transaction {
            client: Self {
                conn: Arc::new(conn),
            },
        })
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) async fn fetch_rows(
        &self,
        sql: &str,
        params: Vec<Param>,
    ) -> Result<Vec<Row>, Error> {
        match &*self.conn {
            Conn::Postgres(pool) => {
                let query = bind_postgres(sql, params);
                let rows = query.fetch_all(pool).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Postgres).collect())
            }
            Conn::Sqlite(pool) => {
                let query = bind_sqlite(sql, params);
                let rows = query.fetch_all(pool).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Sqlite).collect())
            }
            Conn::PostgresHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_postgres(sql, params);
                let rows = query
                    .fetch_all(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Postgres).collect())
            }
            Conn::SqliteHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_sqlite(sql, params);
                let rows = query
                    .fetch_all(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Sqlite).collect())
            }
            Conn::PostgresTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_postgres(sql, params);
                let rows = query.fetch_all(&mut **tx).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Postgres).collect())
            }
            Conn::SqliteTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_sqlite(sql, params);
                let rows = query.fetch_all(&mut **tx).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Sqlite).collect())
            }
        }
    }

    pub(crate) async fn execute_sql(&self, sql: &str, params: Vec<Param>) -> Result<u64, Error> {
        match &*self.conn {
            Conn::Postgres(pool) => {
                let query = bind_postgres(sql, params);
                let result = query.execute(pool).await.map_err(Error::from_sqlx)?;
                Ok(result.rows_affected())
            }
            Conn::Sqlite(pool) => {
                let query = bind_sqlite(sql, params);
                let result = query.execute(pool).await.map_err(Error::from_sqlx)?;
                Ok(result.rows_affected())
            }
            Conn::PostgresHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_postgres(sql, params);
                let result = query
                    .execute(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(result.rows_affected())
            }
            Conn::SqliteHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_sqlite(sql, params);
                let result = query
                    .execute(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(result.rows_affected())
            }
            Conn::PostgresTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_postgres(sql, params);
                let result = query.execute(&mut **tx).await.map_err(Error::from_sqlx)?;
                Ok(result.rows_affected())
            }
            Conn::SqliteTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_sqlite(sql, params);
                let result = query.execute(&mut **tx).await.map_err(Error::from_sqlx)?;
                Ok(result.rows_affected())
            }
        }
    }

    /// Execute a query builder and decode all rows as models.
    pub async fn fetch_models<M: Model>(&self, builder: SqlBuilder) -> Result<Vec<M>, Error> {
        let (sql, params) = builder.finish();
        let rows = self.fetch_rows(&sql, params).await?;
        rows.iter().map(M::from_row).collect()
    }

    pub(crate) async fn fetch_models_static<M: Model>(
        &self,
        sql: &'static str,
        params: Vec<Param>,
    ) -> Result<Vec<M>, Error> {
        let rows = self.fetch_rows_static(sql, params).await?;
        rows.iter().map(M::from_row).collect()
    }

    pub(crate) async fn fetch_one_model_static<M: Model>(
        &self,
        sql: &'static str,
        params: Vec<Param>,
    ) -> Result<Option<M>, Error> {
        match self.fetch_row_static(sql, params).await? {
            Some(row) => Ok(Some(M::from_row(&row)?)),
            None => Ok(None),
        }
    }

    async fn fetch_row_static(
        &self,
        sql: &'static str,
        params: Vec<Param>,
    ) -> Result<Option<Row>, Error> {
        match &*self.conn {
            Conn::Postgres(pool) => {
                let query = bind_postgres_static(sql, params);
                let row = query.fetch_optional(pool).await.map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Postgres))
            }
            Conn::Sqlite(pool) => {
                let query = bind_sqlite_static(sql, params);
                let row = query.fetch_optional(pool).await.map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Sqlite))
            }
            Conn::PostgresHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_postgres_static(sql, params);
                let row = query
                    .fetch_optional(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Postgres))
            }
            Conn::SqliteHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_sqlite_static(sql, params);
                let row = query
                    .fetch_optional(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Sqlite))
            }
            Conn::PostgresTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_postgres_static(sql, params);
                let row = query
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Postgres))
            }
            Conn::SqliteTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_sqlite_static(sql, params);
                let row = query
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Sqlite))
            }
        }
    }

    pub(crate) async fn fetch_one_scalar_i64_static(
        &self,
        sql: &'static str,
        params: Vec<Param>,
    ) -> Result<i64, Error> {
        let rows = self.fetch_rows_static(sql, params).await?;
        let row = rows.first().ok_or(Error::NotFound)?;
        row.get_i64(0)
    }

    pub(crate) async fn fetch_rows_static(
        &self,
        sql: &'static str,
        params: Vec<Param>,
    ) -> Result<Vec<Row>, Error> {
        match &*self.conn {
            Conn::Postgres(pool) => {
                let query = bind_postgres_static(sql, params);
                let rows = query.fetch_all(pool).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Postgres).collect())
            }
            Conn::Sqlite(pool) => {
                let query = bind_sqlite_static(sql, params);
                let rows = query.fetch_all(pool).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Sqlite).collect())
            }
            Conn::PostgresHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_postgres_static(sql, params);
                let rows = query
                    .fetch_all(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Postgres).collect())
            }
            Conn::SqliteHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_sqlite_static(sql, params);
                let rows = query
                    .fetch_all(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Sqlite).collect())
            }
            Conn::PostgresTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_postgres_static(sql, params);
                let rows = query.fetch_all(&mut **tx).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Postgres).collect())
            }
            Conn::SqliteTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_sqlite_static(sql, params);
                let rows = query.fetch_all(&mut **tx).await.map_err(Error::from_sqlx)?;
                Ok(rows.into_iter().map(Row::Sqlite).collect())
            }
        }
    }

    /// Fetch at most one row. Used by `fetch_one` paths so a single-row read
    /// does not decode the whole result set into a `Vec`.
    pub(crate) async fn fetch_row(
        &self,
        sql: &str,
        params: Vec<Param>,
    ) -> Result<Option<Row>, Error> {
        match &*self.conn {
            Conn::Postgres(pool) => {
                let query = bind_postgres(sql, params);
                let row = query.fetch_optional(pool).await.map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Postgres))
            }
            Conn::Sqlite(pool) => {
                let query = bind_sqlite(sql, params);
                let row = query.fetch_optional(pool).await.map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Sqlite))
            }
            Conn::PostgresHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_postgres(sql, params);
                let row = query
                    .fetch_optional(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Postgres))
            }
            Conn::SqliteHeld(connection) => {
                let mut guard = connection.lock().await;
                let connection = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("connection has already been released".into())
                })?;
                let query = bind_sqlite(sql, params);
                let row = query
                    .fetch_optional(&mut **connection)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Sqlite))
            }
            Conn::PostgresTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_postgres(sql, params);
                let row = query
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Postgres))
            }
            Conn::SqliteTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.as_mut().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                let query = bind_sqlite(sql, params);
                let row = query
                    .fetch_optional(&mut **tx)
                    .await
                    .map_err(Error::from_sqlx)?;
                Ok(row.map(Row::Sqlite))
            }
        }
    }

    /// Execute a query builder and decode at most one row as a model.
    pub async fn fetch_one_model<M: Model>(&self, builder: SqlBuilder) -> Result<Option<M>, Error> {
        let (sql, params) = builder.finish();
        match self.fetch_row(&sql, params).await? {
            Some(row) => Ok(Some(M::from_row(&row)?)),
            None => Ok(None),
        }
    }

    /// Execute a query builder and return the first column of the first row as `i64`.
    pub async fn fetch_one_scalar_i64(&self, builder: SqlBuilder) -> Result<i64, Error> {
        let (sql, params) = builder.finish();
        let row = self.fetch_row(&sql, params).await?.ok_or(Error::NotFound)?;
        row.get_i64(0)
    }

    /// Execute a statement builder and return the number of affected rows.
    pub async fn execute_builder(&self, builder: SqlBuilder) -> Result<u64, Error> {
        let (sql, params) = builder.finish();
        self.execute_sql(&sql, params).await
    }

    /// Start a raw SQL query. Values must be passed with [`RawQuery::bind`].
    pub fn query_raw<'a>(&'a self, sql: &str) -> RawQuery<'a> {
        RawQuery {
            client: self,
            sql: sql.to_string(),
            params: Vec::new(),
        }
    }

    /// Execute a statement that returns no rows. Useful for migrations.
    pub async fn execute(&self, sql: &str) -> Result<u64, Error> {
        self.execute_sql(sql, Vec::new()).await
    }
}

/// An open transaction. Derefs to [`Client`] for executing queries.
pub struct Transaction {
    client: Client,
}

impl Transaction {
    /// Return a cheap handle to the client inside this transaction.
    pub fn client(&self) -> Client {
        self.client.clone()
    }

    /// Commit the transaction.
    pub async fn commit(self) -> Result<(), Error> {
        self.client.finish_transaction(true).await
    }

    /// Roll back the transaction.
    pub async fn rollback(self) -> Result<(), Error> {
        self.client.finish_transaction(false).await
    }
}

impl Deref for Transaction {
    type Target = Client;

    fn deref(&self) -> &Self::Target {
        &self.client
    }
}

impl Client {
    async fn finish_transaction(&self, commit: bool) -> Result<(), Error> {
        match &*self.conn {
            Conn::PostgresTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.take().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                if commit {
                    tx.commit().await.map_err(Error::from_sqlx)
                } else {
                    tx.rollback().await.map_err(Error::from_sqlx)
                }
            }
            Conn::SqliteTx(tx) => {
                let mut guard = tx.lock().await;
                let tx = guard.take().ok_or_else(|| {
                    Error::InvalidQuery("transaction has already finished".into())
                })?;
                if commit {
                    tx.commit().await.map_err(Error::from_sqlx)
                } else {
                    tx.rollback().await.map_err(Error::from_sqlx)
                }
            }
            _ => Err(Error::InvalidQuery("not a transaction client".into())),
        }
    }
}

/// A raw SQL query with bound parameters.
pub struct RawQuery<'a> {
    client: &'a Client,
    sql: String,
    params: Vec<Param>,
}

impl<'a> RawQuery<'a> {
    /// Bind one parameter. Placeholder syntax follows the database dialect.
    pub fn bind(mut self, value: impl IntoParam) -> Self {
        self.params.push(value.into_param());
        self
    }

    /// Execute the query and decode all rows as `T`.
    pub async fn fetch_all<T: FromRusmaRow>(self) -> Result<Vec<T>, Error> {
        let rows = self.client.fetch_rows(&self.sql, self.params).await?;
        rows.iter().map(T::from_rusma_row).collect()
    }

    /// Execute the query and decode at most one row as `T`.
    pub async fn fetch_one<T: FromRusmaRow>(self) -> Result<Option<T>, Error> {
        match self.client.fetch_row(&self.sql, self.params).await? {
            Some(row) => Ok(Some(T::from_rusma_row(&row)?)),
            None => Ok(None),
        }
    }

    /// Execute the statement and return the number of affected rows.
    pub async fn execute(self) -> Result<u64, Error> {
        self.client.execute_sql(&self.sql, self.params).await
    }
}

/// A value that can be bound as a query parameter.
pub trait IntoParam {
    /// Convert this value into a runtime parameter.
    fn into_param(self) -> Param;

    /// Null value carrying this type, used when binding `None`.
    fn null_param() -> Param {
        Param::Null(rusma_sql::NullType::Text)
    }
}

impl IntoParam for Param {
    fn into_param(self) -> Param {
        self
    }
}

macro_rules! impl_into_param {
    ($ty:ty, $variant:ident, $null:ident) => {
        impl IntoParam for $ty {
            fn into_param(self) -> Param {
                Param::$variant(self)
            }

            fn null_param() -> Param {
                Param::Null(rusma_sql::NullType::$null)
            }
        }
    };
}

impl_into_param!(bool, Bool, Bool);
impl_into_param!(i32, I32, I32);
impl_into_param!(i64, I64, I64);
impl_into_param!(f64, F64, F64);
impl_into_param!(String, Text, Text);
impl_into_param!(Vec<u8>, Bytes, Bytes);
impl_into_param!(DateTime<Utc>, DateTime, DateTime);
impl_into_param!(NaiveDate, Date, Date);
impl_into_param!(NaiveTime, Time, Time);
impl_into_param!(Decimal, Decimal, Decimal);
impl_into_param!(Value, Json, Json);
impl_into_param!(Uuid, Uuid, Uuid);
impl_into_param!(Vec<String>, ArrayText, ArrayText);
impl_into_param!(Vec<i32>, ArrayI32, ArrayI32);
impl_into_param!(Vec<i64>, ArrayI64, ArrayI64);
impl_into_param!(Vec<f64>, ArrayF64, ArrayF64);
impl_into_param!(Vec<bool>, ArrayBool, ArrayBool);
impl_into_param!(Vec<Uuid>, ArrayUuid, ArrayUuid);
impl_into_param!(Vec<DateTime<Utc>>, ArrayDateTime, ArrayDateTime);
impl_into_param!(Vec<Decimal>, ArrayDecimal, ArrayDecimal);
impl_into_param!(Vec<Value>, ArrayJson, ArrayJson);

impl IntoParam for &str {
    fn into_param(self) -> Param {
        Param::Text(self.to_string())
    }
}

impl<T: IntoParam> IntoParam for Option<T> {
    fn into_param(self) -> Param {
        match self {
            Some(value) => value.into_param(),
            None => T::null_param(),
        }
    }

    fn null_param() -> Param {
        T::null_param()
    }
}

fn bind_postgres<'q>(sql: &'q str, params: Vec<Param>) -> Query<'q, Postgres, PgArguments> {
    bind_postgres_params(sqlx::query(AssertSqlSafe(sql)), params)
}

fn bind_postgres_static(
    sql: &'static str,
    params: Vec<Param>,
) -> Query<'static, Postgres, PgArguments> {
    bind_postgres_params(sqlx::query(sql), params)
}

fn bind_postgres_params<'q>(
    mut query: Query<'q, Postgres, PgArguments>,
    params: Vec<Param>,
) -> Query<'q, Postgres, PgArguments> {
    for param in params {
        query = match param {
            Param::Null(kind) => bind_postgres_null(query, kind),
            Param::Bool(value) => query.bind(value),
            Param::I32(value) => query.bind(value),
            Param::I64(value) => query.bind(value),
            Param::F64(value) => query.bind(value),
            Param::Text(value) => query.bind(value),
            Param::Bytes(value) => query.bind(value),
            Param::DateTime(value) => query.bind(value),
            Param::Date(value) => query.bind(value),
            Param::Time(value) => query.bind(value),
            // Enum values travel as text; the SQL carries the cast to the
            // enum type.
            Param::Enum { value, .. } => query.bind(value),
            Param::NullEnum(_) => query.bind(Option::<String>::None),
            Param::Decimal(value) => query.bind(value),
            Param::Json(value) => query.bind(value),
            Param::Uuid(value) => query.bind(value),
            Param::ArrayText(value) => query.bind(value),
            Param::ArrayI32(value) => query.bind(value),
            Param::ArrayI64(value) => query.bind(value),
            Param::ArrayF64(value) => query.bind(value),
            Param::ArrayBool(value) => query.bind(value),
            Param::ArrayUuid(value) => query.bind(value),
            Param::ArrayDateTime(value) => query.bind(value),
            Param::ArrayDecimal(value) => query.bind(value),
            Param::ArrayJson(value) => query.bind(value),
            _ => query.bind(Option::<String>::None),
        };
    }
    query
}

fn bind_postgres_null<'q>(
    query: Query<'q, Postgres, PgArguments>,
    kind: NullType,
) -> Query<'q, Postgres, PgArguments> {
    match kind {
        NullType::Bool => query.bind(Option::<bool>::None),
        NullType::I32 => query.bind(Option::<i32>::None),
        NullType::I64 => query.bind(Option::<i64>::None),
        NullType::F64 => query.bind(Option::<f64>::None),
        NullType::Text => query.bind(Option::<String>::None),
        NullType::Bytes => query.bind(Option::<Vec<u8>>::None),
        NullType::DateTime => query.bind(Option::<DateTime<Utc>>::None),
        NullType::Date => query.bind(Option::<NaiveDate>::None),
        NullType::Time => query.bind(Option::<NaiveTime>::None),
        NullType::Decimal => query.bind(Option::<Decimal>::None),
        NullType::Json => query.bind(Option::<Value>::None),
        NullType::Uuid => query.bind(Option::<Uuid>::None),
        NullType::ArrayText => query.bind(Option::<Vec<String>>::None),
        NullType::ArrayI32 => query.bind(Option::<Vec<i32>>::None),
        NullType::ArrayI64 => query.bind(Option::<Vec<i64>>::None),
        NullType::ArrayF64 => query.bind(Option::<Vec<f64>>::None),
        NullType::ArrayBool => query.bind(Option::<Vec<bool>>::None),
        NullType::ArrayUuid => query.bind(Option::<Vec<Uuid>>::None),
        NullType::ArrayDateTime => query.bind(Option::<Vec<DateTime<Utc>>>::None),
        NullType::ArrayDecimal => query.bind(Option::<Vec<Decimal>>::None),
        NullType::ArrayJson => query.bind(Option::<Vec<Value>>::None),
        _ => query.bind(Option::<String>::None),
    }
}

fn bind_sqlite<'q>(
    sql: &'q str,
    params: Vec<Param>,
) -> Query<'q, Sqlite, sqlx::sqlite::SqliteArguments> {
    bind_sqlite_params(sqlx::query(AssertSqlSafe(sql)), params)
}

fn bind_sqlite_static(
    sql: &'static str,
    params: Vec<Param>,
) -> Query<'static, Sqlite, sqlx::sqlite::SqliteArguments> {
    bind_sqlite_params(sqlx::query(sql), params)
}

fn bind_sqlite_params<'q>(
    mut query: Query<'q, Sqlite, sqlx::sqlite::SqliteArguments>,
    params: Vec<Param>,
) -> Query<'q, Sqlite, sqlx::sqlite::SqliteArguments> {
    for param in params {
        query = match param {
            Param::Null(_) => query.bind(Option::<String>::None),
            Param::Bool(value) => query.bind(value),
            Param::I32(value) => query.bind(value),
            Param::I64(value) => query.bind(value),
            Param::F64(value) => query.bind(value),
            Param::Text(value) => query.bind(value),
            Param::Bytes(value) => query.bind(value),
            Param::DateTime(value) => query.bind(value),
            Param::Date(value) => query.bind(value),
            Param::Time(value) => query.bind(value),
            Param::Enum { value, .. } => query.bind(value),
            Param::NullEnum(_) => query.bind(Option::<String>::None),
            Param::Decimal(value) => query.bind(value.to_string()),
            Param::Json(value) => query.bind(value.to_string()),
            Param::Uuid(value) => query.bind(value.to_string()),
            Param::ArrayText(_)
            | Param::ArrayI32(_)
            | Param::ArrayI64(_)
            | Param::ArrayF64(_)
            | Param::ArrayBool(_)
            | Param::ArrayUuid(_)
            | Param::ArrayDateTime(_)
            | Param::ArrayDecimal(_)
            | Param::ArrayJson(_) => query.bind(Option::<String>::None),
            _ => query.bind(Option::<String>::None),
        };
    }
    query
}

fn is_sqlite_url(url: &str) -> bool {
    if url.starts_with("sqlite:") || url == ":memory:" {
        return true;
    }
    if let Some((scheme, _)) = url.split_once("://") {
        return scheme.eq_ignore_ascii_case("sqlite");
    }
    if url.contains(':') {
        return false;
    }
    url.ends_with(".db") || url.ends_with(".sqlite") || url.ends_with(".sqlite3")
}

fn is_memory_sqlite(url: &str) -> bool {
    url == ":memory:" || url.contains(":memory:") || url.contains("mode=memory")
}

/// `sqlite:data.db?mode=ro` opens the file without write access.
fn is_read_only_sqlite(url: &str) -> bool {
    url.split_once('?').is_some_and(|(_, query)| {
        query.split('&').any(|pair| {
            matches!(pair.split_once('='), Some(("mode", value)) if value.eq_ignore_ascii_case("ro"))
        })
    })
}
