//! Runtime migration tests.

use std::path::{Path, PathBuf};

use rusma::migrate::{Migration, apply};
use rusma::{Client, Error};

fn temp_db(name: &str) -> (PathBuf, String) {
    let path = std::env::temp_dir().join(format!(
        "rusma-migrations-{name}-{}-{}.db",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
    let url = format!("sqlite:{}", path.to_string_lossy().replace('\\', "/"));
    (path, url)
}

fn cleanup(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_file(path.with_extension("db-wal"));
    let _ = std::fs::remove_file(path.with_extension("db-shm"));
}

async fn table_exists(db: &Client, name: &str) -> bool {
    let (count,): (i64,) = db
        .query_raw(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .bind(name.to_string())
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    count > 0
}

async fn history_ids(db: &Client) -> Vec<String> {
    db.query_raw("SELECT \"id\" FROM \"_rusma_migrations\" ORDER BY \"id\"")
        .fetch_all()
        .await
        .unwrap()
        .into_iter()
        .map(|(id,): (String,)| id)
        .collect()
}

fn migration_error(error: Error) -> String {
    match error {
        Error::Migration(message) => message,
        other => panic!("expected migration error, got {other:?}"),
    }
}

fn legacy_checksum(sql: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in sql.trim_end().bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[tokio::test]
async fn applies_in_id_order_once_and_returns_only_new_ids() {
    let (path, url) = temp_db("order");
    let db = Client::connect(&url).await.unwrap();
    let first = Migration::new("001_a", "CREATE TABLE \"table_a\" (\"id\" INTEGER PRIMARY KEY);");
    let second = Migration::new(
        "002_b",
        "CREATE TABLE \"table_b\" (\"id\" INTEGER PRIMARY KEY);",
    );

    let applied = apply(&db, &[second, first]).await.unwrap();
    assert_eq!(applied, ["001_a", "002_b"]);
    assert!(table_exists(&db, "table_a").await);
    assert!(table_exists(&db, "table_b").await);
    assert_eq!(history_ids(&db).await, ["001_a", "002_b"]);

    let again = apply(&db, &[second, first]).await.unwrap();
    assert!(again.is_empty());
    assert_eq!(history_ids(&db).await, ["001_a", "002_b"]);

    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn empty_input_does_not_create_history() {
    let (path, url) = temp_db("empty");
    let db = Client::connect(&url).await.unwrap();

    let applied = apply(&db, &[]).await.unwrap();
    assert!(applied.is_empty());
    assert!(!table_exists(&db, "_rusma_migrations").await);

    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn rejects_duplicate_and_empty_ids_before_sql() {
    let (path, url) = temp_db("invalid-input");
    let db = Client::connect(&url).await.unwrap();
    let duplicate = [
        Migration::new("001_a", "CREATE TABLE \"table_a\" (\"id\" INTEGER);"),
        Migration::new("001_a", "CREATE TABLE \"table_b\" (\"id\" INTEGER);"),
    ];
    let error = migration_error(apply(&db, &duplicate).await.unwrap_err());
    assert!(error.contains("duplicate migration id"), "{error}");
    assert!(!table_exists(&db, "_rusma_migrations").await);

    let empty = [Migration::new("", "CREATE TABLE \"table_a\" (\"id\" INTEGER);")];
    let error = migration_error(apply(&db, &empty).await.unwrap_err());
    assert!(error.contains("empty migration id"), "{error}");
    assert!(!table_exists(&db, "_rusma_migrations").await);

    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn rejects_unknown_gap_and_newer_history() {
    let (path, url) = temp_db("history");
    let db = Client::connect(&url).await.unwrap();
    let a = Migration::new("001_a", "CREATE TABLE \"table_a\" (\"id\" INTEGER);");
    let b = Migration::new("002_b", "CREATE TABLE \"table_b\" (\"id\" INTEGER);");
    let c = Migration::new("003_c", "CREATE TABLE \"table_c\" (\"id\" INTEGER);");

    apply(&db, &[a, b, c]).await.unwrap();
    let error = migration_error(apply(&db, &[a, b]).await.unwrap_err());
    assert!(error.contains("database has applied migration `003_c`"), "{error}");
    assert!(error.contains("not embedded"), "{error}");
    assert_eq!(history_ids(&db).await, ["001_a", "002_b", "003_c"]);

    let (gap_path, gap_url) = temp_db("gap");
    let gap_db = Client::connect(&gap_url).await.unwrap();
    apply(&gap_db, &[a, c]).await.unwrap();
    let error = migration_error(apply(&gap_db, &[a, b, c]).await.unwrap_err());
    assert!(error.contains("not a contiguous prefix at `003_c`"), "{error}");
    assert!(!table_exists(&gap_db, "table_b").await);
    assert_eq!(history_ids(&gap_db).await, ["001_a", "003_c"]);

    drop(db);
    drop(gap_db);
    cleanup(&path);
    cleanup(&gap_path);
}

#[tokio::test]
async fn rejects_modified_sql_and_upgrades_legacy_checksum() {
    let (path, url) = temp_db("checksum");
    let db = Client::connect(&url).await.unwrap();
    let original = Migration::new(
        "001_a",
        "CREATE TABLE \"table_a\" (\"id\" INTEGER PRIMARY KEY);",
    );
    let changed = Migration::new(
        "001_a",
        "CREATE TABLE \"table_changed\" (\"id\" INTEGER PRIMARY KEY);",
    );

    apply(&db, &[original]).await.unwrap();
    let error = migration_error(apply(&db, &[changed]).await.unwrap_err());
    assert!(error.contains("modified after it was applied"), "{error}");
    assert!(table_exists(&db, "table_a").await);
    assert!(!table_exists(&db, "table_changed").await);

    let (legacy_path, legacy_url) = temp_db("legacy");
    let legacy_db = Client::connect(&legacy_url).await.unwrap();
    let sql = "CREATE TABLE \"table_a\" (\"id\" INTEGER PRIMARY KEY);\n";
    let migration = Migration::new("001_a", sql);
    apply(&legacy_db, &[migration]).await.unwrap();
    let legacy = legacy_checksum(sql);
    legacy_db
        .query_raw("UPDATE \"_rusma_migrations\" SET \"checksum\" = ? WHERE \"id\" = ?")
        .bind(legacy)
        .bind("001_a")
        .execute()
        .await
        .unwrap();

    let applied = apply(&legacy_db, &[migration]).await.unwrap();
    assert!(applied.is_empty());
    let (stored,): (String,) = legacy_db
        .query_raw("SELECT \"checksum\" FROM \"_rusma_migrations\" WHERE \"id\" = ?")
        .bind("001_a")
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.len(), 64, "{stored}");
    assert!(stored
        .chars()
        .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch)));

    drop(db);
    drop(legacy_db);
    cleanup(&path);
    cleanup(&legacy_path);
}

#[tokio::test]
async fn rolls_back_failed_migration_and_resumes() {
    let (path, url) = temp_db("rollback");
    let db = Client::connect(&url).await.unwrap();
    let a = Migration::new("001_a", "CREATE TABLE \"table_a\" (\"id\" INTEGER);");
    let bad = Migration::new(
        "002_b",
        "CREATE TABLE \"table_b\" (\"id\" INTEGER);\nINSERT INTO \"missing_table\" (\"id\") VALUES (1);",
    );
    let good = Migration::new(
        "002_b",
        "CREATE TABLE \"table_b\" (\"id\" INTEGER);\nINSERT INTO \"table_b\" (\"id\") VALUES (1);",
    );

    let error = migration_error(apply(&db, &[a, bad]).await.unwrap_err());
    assert!(error.contains("failed to apply migration 002_b"), "{error}");
    assert!(table_exists(&db, "table_a").await);
    assert!(!table_exists(&db, "table_b").await);
    assert_eq!(history_ids(&db).await, ["001_a"]);

    let applied = apply(&db, &[a, good]).await.unwrap();
    assert_eq!(applied, ["002_b"]);
    assert!(table_exists(&db, "table_b").await);
    assert_eq!(history_ids(&db).await, ["001_a", "002_b"]);

    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn apply_rejects_transaction_and_dedicated_clients() {
    let (path, url) = temp_db("client-kind");
    let db = Client::connect(&url).await.unwrap();
    let migration = [Migration::new(
        "001_a",
        "CREATE TABLE \"table_a\" (\"id\" INTEGER);",
    )];

    let transaction = db.begin().await.unwrap();
    let tx_client = transaction.client();
    let error = migration_error(apply(&tx_client, &migration).await.unwrap_err());
    assert!(error.contains("nested transactions are not supported"), "{error}");
    drop(tx_client);
    transaction.rollback().await.unwrap();

    let held = db.connection().await.unwrap();
    let error = migration_error(apply(&held, &migration).await.unwrap_err());
    assert!(error.contains("nested transactions are not supported"), "{error}");
    assert!(!table_exists(&db, "_rusma_migrations").await);

    drop(held);
    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn generated_client_accepts_the_runtime_migration_api() {
    let (path, url) = temp_db("generated-client");
    let db = rusma_e2e::generated::Client::new(&url).await.unwrap();
    let migration = [Migration::new(
        "001_a",
        "CREATE TABLE \"table_a\" (\"id\" INTEGER);",
    )];

    let applied = rusma_e2e::generated::migrate::apply(&db, &migration)
        .await
        .unwrap();
    assert_eq!(applied, ["001_a"]);
    assert!(table_exists(db.as_rusma(), "table_a").await);

    drop(db);
    cleanup(&path);
}
