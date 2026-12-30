//! Embedded runtime migrations.
//!
//! Applications compile their migration SQL into the binary with
//! [`include_str!`] and call [`apply`] before using the database:
//!
//! ```rust,ignore
//! const MIGRATIONS: &[rusma::migrate::Migration<'static>] = &[
//!     rusma::migrate::Migration::new(
//!         "20261227120000_init",
//!         include_str!("../prisma/migrations/20261227120000_init/migration.sql"),
//!     ),
//! ];
//!
//! let applied = rusma::migrate::apply(&db, MIGRATIONS).await?;
//! ```
//!
//! Migrations apply in ascending ID order, each in its own transaction. A
//! migration transaction contains history creation, checksum validation, SQL
//! execution, and the history insert, so SQLite and PostgreSQL use the same
//! path as the CLI. The return value lists only IDs applied by that call.
//!
//! Every migration runs inside a transaction. SQLite `VACUUM` and `PRAGMA`
//! statements that require autocommit, and PostgreSQL statements such as
//! `CREATE INDEX CONCURRENTLY`, cannot be used in migration files.

use chrono::Utc;
use rusma_sql::Dialect;

use crate::client::{Client, Transaction};
use crate::error::Error;

/// One migration with a stable ID and the SQL to apply.
#[derive(Debug, Clone, Copy)]
pub struct Migration<'a> {
    id: &'a str,
    sql: &'a str,
}

impl<'a> Migration<'a> {
    /// Create a migration. The ID is the history key and the SQL is executed
    /// as one migration transaction when the ID is not yet applied.
    pub const fn new(id: &'a str, sql: &'a str) -> Self {
        Self { id, sql }
    }
}

/// Apply embedded migrations in ascending ID order.
///
/// IDs already present in `_rusma_migrations` are skipped after checksum
/// validation. Duplicate or empty IDs fail before the database is touched.
/// Each newly applied ID is committed separately and returned in order.
///
/// SQLite acquires the write lock with `BEGIN IMMEDIATE` and waits up to the
/// configured `busy_timeout`. An expired wait returns
/// [`Error::MigrationLocked`], which callers may retry. PostgreSQL takes a
/// transaction-scoped advisory lock and waits until it is available.
pub async fn apply<C>(client: &C, migrations: &[Migration<'_>]) -> Result<Vec<String>, Error>
where
    C: AsRef<Client> + ?Sized,
{
    let client = client.as_ref();
    let ordered = ordered_migrations(migrations)?;
    let mut applied = Vec::new();

    loop {
        let transaction = client
            .begin_migration()
            .await
            .map_err(classify_begin_error)?;
        if transaction.dialect() == Dialect::Postgres {
            // The lock is transaction-scoped and released by commit or rollback.
            // READ COMMITTED starts a new snapshot for the history query below,
            // so it observes commits made by the previous lock holder.
            transaction
                .execute("SELECT pg_advisory_xact_lock(1381254477, 1296648018)")
                .await
                .map_err(|error| {
                    Error::Migration(format!(
                        "cannot acquire PostgreSQL migration advisory lock: {error}"
                    ))
                })?;
        }
        let history = load_history(&transaction).await?;
        let next = match &history {
            Some(rows) => validate_history(&transaction, &ordered, rows).await?,
            None => 0,
        };
        if next == ordered.len() {
            commit(transaction).await?;
            break;
        }
        let migration = ordered[next];
        apply_pending(&transaction, history.is_some(), migration).await?;
        commit(transaction).await?;
        applied.push(migration.id.to_string());
    }

    Ok(applied)
}

fn classify_begin_error(error: Error) -> Error {
    if let Error::Database(sqlx_error) = &error
        && let sqlx::Error::Database(database_error) = sqlx_error
        && let Some(code) = database_error.code()
        && let Ok(code) = code.parse::<i32>()
        && sqlite_code_is_busy(code)
    {
        return Error::MigrationLocked(format!(
            "SQLite is locked while starting the migration transaction; another rusma migrate process may be running. Retry after it finishes: {error}"
        ));
    }
    Error::Migration(format!("could not start migration transaction: {error}"))
}

fn sqlite_code_is_busy(code: i32) -> bool {
    code & 0xff == 5
}

fn ordered_migrations<'a, 'b>(
    migrations: &'a [Migration<'b>],
) -> Result<Vec<&'a Migration<'b>>, Error> {
    for migration in migrations {
        if migration.id.is_empty() {
            return Err(Error::Migration("empty migration id".into()));
        }
    }
    let mut ordered = migrations.iter().collect::<Vec<_>>();
    ordered.sort_by(|left, right| left.id.cmp(right.id));
    for pair in ordered.windows(2) {
        if pair[0].id == pair[1].id {
            return Err(Error::Migration(format!(
                "duplicate migration id `{}`",
                pair[0].id
            )));
        }
    }
    Ok(ordered)
}

async fn load_history(client: &Client) -> Result<Option<Vec<(String, String)>>, Error> {
    if !history_exists(client).await? {
        return Ok(None);
    }
    let rows = client
        .query_raw("SELECT \"id\", \"checksum\" FROM \"_rusma_migrations\" ORDER BY \"id\"")
        .fetch_all()
        .await
        .map_err(|error| Error::Migration(format!("cannot read migration history: {error}")))?;
    Ok(Some(rows))
}

async fn history_exists(client: &Client) -> Result<bool, Error> {
    let query = match client.dialect() {
        Dialect::Postgres => {
            "SELECT COUNT(*) FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_name = '_rusma_migrations'"
        }
        Dialect::Sqlite => {
            "SELECT COUNT(*) FROM sqlite_master \
             WHERE type = 'table' AND name = '_rusma_migrations'"
        }
        _ => return Err(Error::Migration("unsupported database dialect".into())),
    };
    let (count,): (i64,) = client
        .query_raw(query)
        .fetch_one()
        .await
        .map_err(|error| Error::Migration(format!("cannot check migration history: {error}")))?
        .ok_or_else(|| Error::Migration("migration history check returned no row".into()))?;
    Ok(count > 0)
}

async fn validate_history(
    client: &Client,
    ordered: &[&Migration<'_>],
    rows: &[(String, String)],
) -> Result<usize, Error> {
    for (index, (id, stored)) in rows.iter().enumerate() {
        let Some(expected) = ordered.get(index) else {
            return Err(unknown_history(id));
        };
        if expected.id != id {
            if ordered.iter().any(|migration| migration.id == id) {
                return Err(Error::Migration(format!(
                    "migration history is not a contiguous prefix at `{id}`"
                )));
            }
            return Err(unknown_history(id));
        }
        let current = checksum(expected.sql);
        if stored == &current {
            continue;
        }
        if legacy_checksum_matches(stored, expected.sql) {
            update_checksum(client, id, &current).await?;
            continue;
        }
        return Err(Error::Migration(format!(
            "migration {id} was modified after it was applied"
        )));
    }
    Ok(rows.len())
}

fn unknown_history(id: &str) -> Error {
    Error::Migration(format!(
        "database has applied migration `{id}`, which is not embedded in this application"
    ))
}

async fn apply_pending(
    client: &Client,
    history_exists: bool,
    migration: &Migration<'_>,
) -> Result<(), Error> {
    if !history_exists {
        ensure_history(client).await?;
    }
    for statement in split_sql(migration.sql) {
        client.execute(&statement).await.map_err(|error| {
            Error::Migration(format!(
                "failed to apply migration {}: `{}`: {error}",
                migration.id,
                short(&statement)
            ))
        })?;
    }
    let checksum = checksum(migration.sql);
    let applied_at = Utc::now().to_rfc3339();
    let placeholders = match client.dialect() {
        Dialect::Postgres => "$1, $2, $3",
        Dialect::Sqlite => "?, ?, ?",
        _ => return Err(Error::Migration("unsupported database dialect".into())),
    };
    client
        .query_raw(&format!(
            "INSERT INTO \"_rusma_migrations\" (\"id\", \"checksum\", \"applied_at\") VALUES ({placeholders})"
        ))
        .bind(migration.id.to_string())
        .bind(checksum)
        .bind(applied_at)
        .execute()
        .await
        .map_err(|error| {
            Error::Migration(format!(
                "cannot record migration {}: {error}",
                migration.id
            ))
        })?;
    Ok(())
}

async fn ensure_history(client: &Client) -> Result<(), Error> {
    client
        .execute(
            "CREATE TABLE IF NOT EXISTS \"_rusma_migrations\" (\
             \"id\" TEXT PRIMARY KEY, \"checksum\" TEXT NOT NULL, \"applied_at\" TEXT NOT NULL)",
        )
        .await
        .map_err(|error| Error::Migration(format!("cannot create migration history: {error}")))?;
    Ok(())
}

async fn update_checksum(client: &Client, id: &str, checksum: &str) -> Result<(), Error> {
    let statement = match client.dialect() {
        Dialect::Postgres => "UPDATE \"_rusma_migrations\" SET \"checksum\" = $1 WHERE \"id\" = $2",
        Dialect::Sqlite => "UPDATE \"_rusma_migrations\" SET \"checksum\" = ? WHERE \"id\" = ?",
        _ => return Err(Error::Migration("unsupported database dialect".into())),
    };
    client
        .query_raw(statement)
        .bind(checksum.to_string())
        .bind(id.to_string())
        .execute()
        .await
        .map_err(|error| {
            Error::Migration(format!(
                "cannot upgrade the checksum for migration {id}: {error}"
            ))
        })?;
    Ok(())
}

async fn commit(transaction: Transaction) -> Result<(), Error> {
    transaction
        .commit()
        .await
        .map_err(|error| Error::Migration(format!("cannot commit migration: {error}")))
}

fn split_sql(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let mut statements = Vec::new();
    let mut current = String::with_capacity(sql.len().min(64 * 1024));
    let mut is_trigger: Option<bool> = None;
    let mut scan_offset = 0usize;
    let mut trigger_depth = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        let byte = bytes[i];

        // Line comment: a semicolon inside it does not end a statement.
        if byte == b'-' && bytes.get(i + 1) == Some(&b'-') {
            let start = i;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            current.push_str(&sql[start..i]);
            continue;
        }

        // Block comment, including PostgreSQL's nested form.
        if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let start = i;
            let mut depth = 0usize;
            while i < bytes.len() {
                if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth = depth.saturating_sub(1);
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            current.push_str(&sql[start..i]);
            continue;
        }

        if byte == b'\'' || byte == b'"' {
            let start = i;
            let escape_backslash = byte == b'\''
                && i > 0
                && matches!(bytes[i - 1], b'E' | b'e')
                && (i < 2
                    || !sql[..i - 1]
                        .chars()
                        .next_back()
                        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_'));
            i += 1;
            while i < bytes.len() {
                let c = bytes[i];
                i += 1;
                if escape_backslash && c == b'\\' && i < bytes.len() {
                    i += sql[i..].chars().next().map_or(1, char::len_utf8);
                    continue;
                }
                if c == byte {
                    if bytes.get(i) == Some(&byte) {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            current.push_str(&sql[start..i]);
            continue;
        }

        // Dollar-quoted string, e.g. $$body$$ or $fn$body$fn$.
        if byte == b'$'
            && let Some(tag) = dollar_tag(sql, i)
        {
            let start = i;
            i += tag.len();
            if let Some(offset) = sql[i..].find(tag) {
                i += offset + tag.len();
            } else {
                i = sql.len();
            }
            current.push_str(&sql[start..i]);
            continue;
        }

        if byte == b';' {
            let trigger = *is_trigger.get_or_insert_with(|| looks_like_trigger(&current));
            if trigger {
                scan_trigger_depth(&current, scan_offset, &mut trigger_depth);
            }
            if trigger && trigger_depth > 0 {
                current.push(';');
                scan_offset = current.len();
                i += 1;
                continue;
            }
            if !current.trim().is_empty() {
                statements.push(current.trim().to_string());
            }
            current.clear();
            is_trigger = None;
            scan_offset = 0;
            trigger_depth = 0;
            i += 1;
            continue;
        }

        let start = i;
        i += 1;
        while i < bytes.len() && !matches!(bytes[i], b'-' | b'/' | b'\'' | b'"' | b'$' | b';') {
            i += 1;
        }
        current.push_str(&sql[start..i]);
    }

    if !current.trim().is_empty() {
        statements.push(current.trim().to_string());
    }
    statements
}

fn dollar_tag(sql: &str, start: usize) -> Option<&str> {
    let mut end = start + 1;
    for (offset, ch) in sql[start + 1..].char_indices() {
        if ch.is_alphanumeric() || ch == '_' {
            end = start + 1 + offset + ch.len_utf8();
        } else {
            break;
        }
    }
    if sql[end..].starts_with('$') {
        Some(&sql[start..=end])
    } else {
        None
    }
}

fn looks_like_trigger(sql: &str) -> bool {
    let upper = strip_leading_comments(sql).to_ascii_uppercase();
    let mut words = upper.split_whitespace();
    if words.next() != Some("CREATE") {
        return false;
    }
    for word in words {
        match word {
            "OR" | "REPLACE" => {}
            "TEMP" | "TEMPORARY" | "CONSTRAINT" => {}
            "TRIGGER" => return true,
            _ => return false,
        }
    }
    false
}

/// Skip `--` and `/* */` comments before the first keyword, so a commented
/// trigger body is still recognised as a trigger.
fn strip_leading_comments(sql: &str) -> &str {
    let mut rest = sql.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix("--") {
            rest = after
                .split_once('\n')
                .map(|(_, tail)| tail)
                .unwrap_or("")
                .trim_start();
            continue;
        }
        if let Some(after) = rest.strip_prefix("/*") {
            rest = match after.split_once("*/") {
                Some((_, tail)) => tail.trim_start(),
                None => "",
            };
            continue;
        }
        return rest;
    }
}

/// Update the `BEGIN`/`CASE` block depth for the trigger text appended since
/// `start`, ignoring strings and comments.
fn scan_trigger_depth(sql: &str, mut i: usize, depth: &mut usize) {
    let bytes = sql.as_bytes();
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'-' && bytes.get(i + 1) == Some(&b'-') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if byte == b'\'' || byte == b'"' {
            let quote = byte;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == quote {
                    if bytes.get(i + 1) == Some(&quote) {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if byte == b'$'
            && let Some(tag) = dollar_tag(sql, i)
        {
            i += tag.len();
            if let Some(offset) = sql[i..].find(tag) {
                i += offset + tag.len();
            } else {
                i = sql.len();
            }
            continue;
        }
        if byte.is_ascii_alphabetic() || byte == b'_' {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &sql[start..i];
            if word.eq_ignore_ascii_case("BEGIN") || word.eq_ignore_ascii_case("CASE") {
                *depth += 1;
            } else if word.eq_ignore_ascii_case("END") {
                *depth = depth.saturating_sub(1);
            }
            continue;
        }
        if byte >= 0x80 {
            i += sql[i..].chars().next().map_or(1, char::len_utf8);
        } else {
            i += 1;
        }
    }
}

fn checksum(sql: &str) -> String {
    // Trailing whitespace differs between an in-memory statement list and the
    // file it was written to. Both sides hash the same trimmed text.
    let digest = crate::id::sha256(sql.trim_end().as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The pre-1.0 checksum format, kept so existing `_rusma_migrations` rows can
/// be verified and upgraded instead of being reported as modified.
fn legacy_checksum(sql: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in sql.trim_end().bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn legacy_checksum_matches(stored: &str, sql: &str) -> bool {
    stored.len() == 16
        && stored.bytes().all(|byte| byte.is_ascii_hexdigit())
        && stored.eq_ignore_ascii_case(&legacy_checksum(sql))
}

fn short(sql: &str) -> String {
    let single = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() > 80 {
        let mut out: String = single.chars().take(77).collect();
        out.push_str("...");
        out
    } else {
        single
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_sql_handles_comments_and_dollar_quotes() {
        let sql = "SELECT 1; -- a; b\nSELECT ';'; SELECT $$a;b$$; SELECT $fn$x;y$fn$";
        let parts = split_sql(sql);
        assert_eq!(parts.len(), 4, "{parts:?}");
        assert_eq!(parts[0], "SELECT 1");
        assert!(parts[1].contains("';'"), "{parts:?}");
        assert!(parts[2].contains("$$a;b$$"), "{parts:?}");
        assert!(parts[3].contains("$fn$x;y$fn$"), "{parts:?}");
    }

    #[test]
    fn split_sql_keeps_trigger_bodies_whole() {
        let sql = "CREATE TRIGGER t AFTER INSERT ON x BEGIN UPDATE x SET a = 1; UPDATE x SET b = 2; END; SELECT 1;";
        let parts = split_sql(sql);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts[0].ends_with("END"), "{parts:?}");
        assert_eq!(parts[1], "SELECT 1");
    }

    #[test]
    fn split_sql_keeps_case_end_inside_a_trigger_whole() {
        let sql = "CREATE TRIGGER t AFTER UPDATE ON x BEGIN UPDATE x SET a = CASE WHEN NEW.a > 0 THEN 1 ELSE 0 END; END; SELECT 1;";
        let parts = split_sql(sql);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts[0].ends_with("END"), "{parts:?}");
        assert_eq!(parts[1], "SELECT 1");
    }

    #[test]
    fn split_sql_scans_large_trigger_bodies_in_linear_time() {
        let mut sql = String::from("CREATE TRIGGER t AFTER INSERT ON x BEGIN ");
        for _ in 0..20_000 {
            sql.push_str("UPDATE x SET a = 1; ");
        }
        sql.push_str("END; SELECT 1;");
        let started = std::time::Instant::now();
        let parts = split_sql(&sql);
        let elapsed = started.elapsed();
        assert_eq!(parts.len(), 2, "{}", parts.len());
        assert!(parts[0].ends_with("END"));
        assert_eq!(parts[1], "SELECT 1");
        assert!(
            elapsed < std::time::Duration::from_secs(10),
            "split_sql took {elapsed:?}"
        );
    }

    #[test]
    fn short_respects_char_boundaries() {
        let sql = "あ".repeat(100);
        assert_eq!(short(&sql).chars().count(), 80);
    }

    #[test]
    fn split_sql_sees_a_trigger_behind_a_leading_comment() {
        let sql = "-- created by hand\n/* keep */ CREATE TRIGGER t AFTER INSERT ON x \
                   BEGIN UPDATE x SET a = 1; END; SELECT 1;";
        let parts = split_sql(sql);
        assert_eq!(parts.len(), 2, "{parts:?}");
        assert!(parts[0].ends_with("END"), "{parts:?}");
        assert_eq!(parts[1], "SELECT 1");
    }

    #[test]
    fn split_sql_recognises_trigger_variants() {
        for prefix in [
            "CREATE OR REPLACE TRIGGER",
            "CREATE CONSTRAINT TRIGGER",
            "CREATE OR REPLACE CONSTRAINT TRIGGER",
        ] {
            let sql =
                format!("{prefix} t AFTER INSERT ON x BEGIN UPDATE x SET a = 1; END; SELECT 1;");
            let parts = split_sql(&sql);
            assert_eq!(parts.len(), 2, "{prefix}: {parts:?}");
            assert!(parts[0].ends_with("END"), "{prefix}: {parts:?}");
            assert_eq!(parts[1], "SELECT 1");
        }
    }

    #[test]
    fn checksum_is_sha256_hex() {
        let digest = checksum("SELECT 1;");
        assert_eq!(digest.len(), 64);
        assert!(digest.chars().all(|ch| ch.is_ascii_hexdigit()));
    }

    #[test]
    fn checksum_ignores_trailing_whitespace() {
        assert_eq!(checksum("SELECT 1;"), checksum("SELECT 1;\n\n"));
        assert_ne!(checksum("SELECT 1;"), checksum("SELECT 2;"));
    }

    #[test]
    fn sqlite_busy_codes_use_the_primary_result_code() {
        for code in [5, 261, 517] {
            assert!(sqlite_code_is_busy(code), "{code}");
        }
        for code in [6, 1, 20] {
            assert!(!sqlite_code_is_busy(code), "{code}");
        }
    }

    #[test]
    fn legacy_checksum_matches_fnv1a_and_only_accepts_matching_files() {
        assert_eq!(legacy_checksum(""), "cbf29ce484222325");
        assert_eq!(legacy_checksum("a"), "af63dc4c8601ec8c");
        let legacy = legacy_checksum("SELECT 1;");
        assert!(legacy_checksum_matches(&legacy, "SELECT 1;\n"));
        assert!(!legacy_checksum_matches(&legacy, "SELECT 2;"));
        assert!(!legacy_checksum_matches(
            &checksum("SELECT 1;"),
            "SELECT 1;"
        ));
    }
}
