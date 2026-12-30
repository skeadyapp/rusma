//! Runtime migration tests.

use std::path::{Path, PathBuf};
use std::time::Duration;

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
        .query_raw("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?")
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
    let first = Migration::new(
        "001_a",
        "CREATE TABLE \"table_a\" (\"id\" INTEGER PRIMARY KEY);",
    );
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

    let empty = [Migration::new(
        "",
        "CREATE TABLE \"table_a\" (\"id\" INTEGER);",
    )];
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
    assert!(
        error.contains("database has applied migration `003_c`"),
        "{error}"
    );
    assert!(error.contains("not embedded"), "{error}");
    assert_eq!(history_ids(&db).await, ["001_a", "002_b", "003_c"]);

    let (gap_path, gap_url) = temp_db("gap");
    let gap_db = Client::connect(&gap_url).await.unwrap();
    apply(&gap_db, &[a, c]).await.unwrap();
    let error = migration_error(apply(&gap_db, &[a, b, c]).await.unwrap_err());
    assert!(
        error.contains("not a contiguous prefix at `003_c`"),
        "{error}"
    );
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
    assert!(
        stored
            .chars()
            .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch))
    );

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
    assert!(
        error.contains("nested transactions are not supported"),
        "{error}"
    );
    drop(tx_client);
    transaction.rollback().await.unwrap();

    let held = db.connection().await.unwrap();
    let error = migration_error(apply(&held, &migration).await.unwrap_err());
    assert!(
        error.contains("nested transactions are not supported"),
        "{error}"
    );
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

#[tokio::test]
async fn close_invalidates_clones_and_waits_for_held_connections() {
    let (path, url) = temp_db("close-held");
    let db = Client::connect(&url).await.unwrap();
    let held = db.connection().await.unwrap();
    let closer = db.clone();
    let close_task = tokio::spawn(async move {
        closer.close().await;
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !close_task.is_finished(),
        "close returned while a held connection was still open"
    );
    drop(held);
    tokio::time::timeout(Duration::from_secs(5), close_task)
        .await
        .expect("close timed out")
        .expect("close task");
    let result: Result<Option<(i64,)>, Error> = db.query_raw("SELECT 1").fetch_one().await;
    assert!(result.is_err(), "a closed client must reject queries");

    cleanup(&path);
}

#[tokio::test]
async fn close_waits_for_open_transaction() {
    let (path, url) = temp_db("close-transaction");
    let db = Client::connect(&url).await.unwrap();
    let transaction = db.begin().await.unwrap();
    let closer = db.clone();
    let close_task = tokio::spawn(async move {
        closer.close().await;
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !close_task.is_finished(),
        "close returned while a transaction was still open"
    );
    transaction.rollback().await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), close_task)
        .await
        .expect("close timed out")
        .expect("close task");

    cleanup(&path);
}

#[tokio::test]
async fn generated_client_exposes_close() {
    let (path, url) = temp_db("generated-close");
    let db = rusma_e2e::generated::Client::new(&url).await.unwrap();
    let clone = db.clone();
    db.close().await;
    assert!(clone.execute_raw("SELECT 1").await.is_err());

    cleanup(&path);
}

#[tokio::test]
async fn waits_for_sqlite_writer_then_applies() {
    let (path, url) = temp_db("waits-for-writer");
    let db = Client::connect(&url).await.unwrap();
    let writer = Client::connect(&url).await.unwrap();
    let held = writer.connection().await.unwrap();
    held.execute("BEGIN IMMEDIATE").await.unwrap();

    let applying = db.clone();
    let task = tokio::spawn(async move {
        let migration = [Migration::new(
            "001_a",
            "CREATE TABLE \"table_a\" (\"id\" INTEGER);",
        )];
        apply(&applying, &migration).await
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        !task.is_finished(),
        "apply returned while another connection held the write lock"
    );
    held.execute("ROLLBACK").await.unwrap();
    drop(held);

    let applied = tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .expect("apply timed out")
        .expect("apply task")
        .unwrap();
    assert_eq!(applied, ["001_a"]);
    assert!(table_exists(&db, "table_a").await);

    drop(writer);
    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn sqlite_busy_timeout_option_returns_migration_locked() {
    let (path, url) = temp_db("busy-timeout");
    let options = rusma::ClientOptions::new().with_sqlite_busy_timeout(Duration::from_millis(100));
    let db = Client::connect_with(&url, options).await.unwrap();
    let writer = Client::connect(&url).await.unwrap();
    let held = writer.connection().await.unwrap();
    held.execute("BEGIN IMMEDIATE").await.unwrap();
    let migration = [Migration::new(
        "001_a",
        "CREATE TABLE \"table_a\" (\"id\" INTEGER);",
    )];

    let started = std::time::Instant::now();
    let error = apply(&db, &migration).await.unwrap_err();
    let elapsed = started.elapsed();
    assert!(matches!(error, Error::MigrationLocked(_)), "{error:?}");
    assert!(
        elapsed < Duration::from_secs(2),
        "busy timeout took {elapsed:?}"
    );

    held.execute("ROLLBACK").await.unwrap();
    drop(held);
    let applied = apply(&db, &migration).await.unwrap();
    assert_eq!(applied, ["001_a"]);

    drop(writer);
    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn sql_execution_error_is_migration_not_locked() {
    let (path, url) = temp_db("sql-error");
    let db = Client::connect(&url).await.unwrap();
    let migration = [Migration::new("001_a", "NOT VALID SQL;")];

    let error = apply(&db, &migration).await.unwrap_err();
    assert!(
        matches!(error, Error::Migration(_)),
        "expected Migration, got {error:?}"
    );

    drop(db);
    cleanup(&path);
}

#[tokio::test]
async fn concurrent_sqlite_clients_split_or_serialize_migrations() {
    let (path, url) = temp_db("concurrent");
    let first = Client::connect(&url).await.unwrap();
    let second = Client::connect(&url).await.unwrap();
    let gate = Client::connect(&url).await.unwrap();
    let held = gate.connection().await.unwrap();
    held.execute("BEGIN IMMEDIATE").await.unwrap();
    let migrations = [
        Migration::new("001_a", "CREATE TABLE \"table_a\" (\"id\" INTEGER);"),
        Migration::new("002_b", "CREATE TABLE \"table_b\" (\"id\" INTEGER);"),
    ];

    let first_task = tokio::spawn(async move { apply(&first, &migrations).await });
    let second_task = tokio::spawn(async move { apply(&second, &migrations).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    held.execute("ROLLBACK").await.unwrap();
    drop(held);

    let first_applied = tokio::time::timeout(Duration::from_secs(5), first_task)
        .await
        .expect("first apply timed out")
        .expect("first apply task")
        .expect("first apply result");
    let second_applied = tokio::time::timeout(Duration::from_secs(5), second_task)
        .await
        .expect("second apply timed out")
        .expect("second apply task")
        .expect("second apply result");
    let mut union = first_applied
        .iter()
        .chain(second_applied.iter())
        .cloned()
        .collect::<Vec<_>>();
    union.sort();
    assert_eq!(union, ["001_a", "002_b"]);

    assert!(table_exists(&gate, "table_a").await);
    assert!(table_exists(&gate, "table_b").await);
    assert_eq!(history_ids(&gate).await, ["001_a", "002_b"]);

    drop(gate);
    cleanup(&path);
}

#[tokio::test]
async fn postgres_concurrent_apply_serializes_and_tracks_history() {
    let Ok(url) = std::env::var("RUSMA_TEST_PG_URL") else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    let admin = Client::connect(&url).await.unwrap();
    for statement in [
        "DROP TABLE IF EXISTS \"migration_b\"",
        "DROP TABLE IF EXISTS \"migration_a\"",
        "DROP TABLE IF EXISTS \"_rusma_migrations\"",
    ] {
        admin.execute(statement).await.unwrap();
    }

    let first = Client::connect(&url).await.unwrap();
    let second = Client::connect(&url).await.unwrap();
    let migrations = [
        Migration::new(
            "001_a",
            "SELECT pg_sleep(0.2);\nCREATE TABLE \"migration_a\" (\"id\" INTEGER PRIMARY KEY);\nINSERT INTO \"migration_a\" (\"id\") VALUES (1);",
        ),
        Migration::new(
            "002_b",
            "SELECT pg_sleep(0.2);\nCREATE TABLE \"migration_b\" (\"id\" INTEGER PRIMARY KEY);\nINSERT INTO \"migration_b\" (\"id\") VALUES (1);",
        ),
    ];
    let barrier = std::sync::Arc::new(tokio::sync::Barrier::new(2));
    let first_barrier = barrier.clone();
    let first_task = tokio::spawn(async move {
        first_barrier.wait().await;
        apply(&first, &migrations).await
    });
    let second_task = tokio::spawn(async move {
        barrier.wait().await;
        apply(&second, &migrations).await
    });

    let first_applied = tokio::time::timeout(Duration::from_secs(10), first_task)
        .await
        .expect("first postgres apply timed out")
        .expect("first postgres apply task")
        .expect("first postgres apply result");
    let second_applied = tokio::time::timeout(Duration::from_secs(10), second_task)
        .await
        .expect("second postgres apply timed out")
        .expect("second postgres apply task")
        .expect("second postgres apply result");
    let mut union = first_applied
        .iter()
        .chain(second_applied.iter())
        .cloned()
        .collect::<Vec<_>>();
    union.sort();
    assert_eq!(union, ["001_a", "002_b"]);

    for table in ["migration_a", "migration_b"] {
        let rows: Vec<(i32,)> = admin
            .query_raw(&format!("SELECT \"id\" FROM \"{table}\""))
            .fetch_all()
            .await
            .unwrap();
        assert_eq!(rows.len(), 1, "{table}: {rows:?}");
        assert_eq!(rows[0].0, 1);
    }
    let history: Vec<(String, String)> = admin
        .query_raw("SELECT \"id\", \"checksum\" FROM \"_rusma_migrations\" ORDER BY \"id\"")
        .fetch_all()
        .await
        .unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[0].0, "001_a");
    assert_eq!(history[1].0, "002_b");
    for (id, checksum) in &history {
        assert_eq!(checksum.len(), 64, "{}: {checksum}", id);
        assert!(
            checksum
                .chars()
                .all(|ch| ch.is_ascii_digit() || ('a'..='f').contains(&ch)),
            "{id}: {checksum}"
        );
    }

    for statement in [
        "DROP TABLE IF EXISTS \"migration_b\"",
        "DROP TABLE IF EXISTS \"migration_a\"",
        "DROP TABLE IF EXISTS \"_rusma_migrations\"",
    ] {
        admin.execute(statement).await.unwrap();
    }
    drop(admin);
}
