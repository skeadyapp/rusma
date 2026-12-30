use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "rusma-cli-{name}-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rusma"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn init_generate_migrate_and_check() {
    let dir = temp_dir("flow");
    let output = run(&dir, &["init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(dir.join("prisma/schema.prisma").exists());
    assert!(dir.join("rusma.toml").exists());
    assert!(dir.join(".env").exists());

    let output = run(&dir, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let output = run(&dir, &["generate"]);
    assert!(output.status.success(), "{}", stderr(&output));
    for file in ["mod.rs", "models.rs", "inputs.rs", "sql.rs"] {
        assert!(dir.join("src/rusma").join(file).exists(), "{file}");
    }

    let output = run(&dir, &["migrate", "dev", "--name", "init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(dir.join("dev.db").exists());
    let migrations = fs::read_dir(dir.join("prisma/migrations")).unwrap().count();
    assert_eq!(migrations, 1);

    let output = run(&dir, &["migrate", "status"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("applied"));

    // The SQL applied by `migrate dev` must hash to the same value as the
    // file it wrote, so a later `migrate deploy` does not call it modified.
    let output = run(&dir, &["migrate", "deploy"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("0 migration(s) applied"));

    let output = run(&dir, &["db", "pull"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let schema = fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap();
    assert!(schema.contains("model User"));
    assert!(dir.join("prisma/schema.prisma.bak").exists());

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migrate_deploy_accepts_and_upgrades_legacy_checksums() {
    let dir = temp_dir("legacy-checksum");
    let output = run(&dir, &["init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run(&dir, &["migrate", "dev", "--name", "init"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let migrations_dir = dir.join("prisma/migrations");
    let migration_dir = fs::read_dir(&migrations_dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let migration_sql = migration_dir.join("migration.sql");
    let sql = fs::read_to_string(&migration_sql).unwrap();
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in sql.trim_end().bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    let legacy = format!("{hash:016x}");

    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    db.execute(&format!(
        "UPDATE \"_rusma_migrations\" SET \"checksum\" = '{legacy}'"
    ))
    .await
    .unwrap();
    drop(db);

    let output = run(&dir, &["migrate", "deploy"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("0 migration(s) applied"));

    let db = rusma::Client::connect(&db_url).await.expect("reconnect");
    let stored: (String,) = db
        .query_raw("SELECT \"checksum\" FROM \"_rusma_migrations\"")
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.0.len(), 64, "{}", stored.0);
    assert!(stored.0.chars().all(|ch| ch.is_ascii_hexdigit()));
    drop(db);

    fs::write(&migration_sql, format!("{sql}\n-- edited\n")).unwrap();
    let output = run(&dir, &["migrate", "deploy"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    assert!(stderr(&output).contains("modified after it was applied"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fmt_check_detects_messy_schema() {
    let dir = temp_dir("fmt");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db { provider=\"sqlite\" }\nmodel User{\nid Int @id\n}\n",
    )
    .unwrap();
    let output = run(&dir, &["fmt", "--check"]);
    assert_eq!(output.status.code(), Some(1));
    let output = run(&dir, &["fmt"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run(&dir, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_sql_writes_schema() {
    let dir = temp_dir("import");
    fs::write(
        dir.join("input.sql"),
        "CREATE TABLE \"Tag\" (\"id\" INTEGER PRIMARY KEY AUTOINCREMENT, \"name\" TEXT NOT NULL UNIQUE);",
    )
    .unwrap();
    let output = run(
        &dir,
        &[
            "import",
            "sql",
            "input.sql",
            "--provider",
            "sqlite",
            "--out",
            "out.prisma",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let schema = fs::read_to_string(dir.join("out.prisma")).unwrap();
    assert!(schema.contains("model Tag"));
    assert!(schema.contains("@unique"));
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn db_pull_and_import_sql_skip_partial_indexes_with_operators() {
    let dir = temp_dir("partial-ops");
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    let ddl = r#"
        CREATE TABLE "Item" (
            "id" INTEGER PRIMARY KEY,
            "a" INTEGER,
            "email" TEXT,
            "deleted_at" TEXT,
            "attempts" INTEGER
        );
        CREATE INDEX "Item_a_pos" ON "Item" ("a") WHERE a > 0;
        CREATE UNIQUE INDEX "Item_email_active" ON "Item" ("email")
            WHERE deleted_at IS NOT NULL AND attempts != 0;
        CREATE INDEX "Item_a_idx" ON "Item" ("a");
        CREATE TABLE _items (_id INTEGER PRIMARY KEY, name TEXT);
    "#;
    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    for statement in ddl.split(';').map(str::trim).filter(|sql| !sql.is_empty()) {
        db.execute(statement).await.expect(statement);
    }
    drop(db);

    let output = run(&dir, &["db", "pull"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let schema = fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap();
    assert!(schema.contains("@@index([a]"), "{schema}");
    assert!(!schema.contains("@@unique"), "{schema}");
    assert!(!schema.contains("Item_a_pos"), "{schema}");
    assert!(!schema.contains("Item_email_active"), "{schema}");
    assert!(schema.contains("_id"), "{schema}");
    assert!(schema.contains("@@map(\"_items\")"), "{schema}");

    fs::write(dir.join("input.sql"), ddl).unwrap();
    let output = run(
        &dir,
        &[
            "import",
            "sql",
            "input.sql",
            "--provider",
            "sqlite",
            "--out",
            "out.prisma",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let imported = fs::read_to_string(dir.join("out.prisma")).unwrap();
    assert!(imported.contains("@@index([a]"), "{imported}");
    assert!(!imported.contains("@@unique"), "{imported}");
    assert!(!imported.contains("Item_a_pos"), "{imported}");
    assert!(!imported.contains("Item_email_active"), "{imported}");
    assert!(imported.contains("_id"), "{imported}");
    assert!(imported.contains("@@map(\"_items\")"), "{imported}");
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn db_pull_standalone_unique_index_generates_single_field_unique_input() {
    let dir = temp_dir("pull-single-unique");
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    db.execute("CREATE TABLE \"Item\" (\"id\" INTEGER PRIMARY KEY, \"code\" TEXT NOT NULL)")
        .await
        .unwrap();
    db.execute("CREATE UNIQUE INDEX \"Item_code_key\" ON \"Item\" (\"code\")")
        .await
        .unwrap();
    drop(db);

    let output = run(&dir, &["db", "pull"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let schema = fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap();
    assert!(schema.contains("@@unique([code])"), "{schema}");
    let output = run(&dir, &["generate"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let inputs = fs::read_to_string(dir.join("src/rusma/inputs.rs")).unwrap();
    assert!(
        inputs.contains("pub fn code(value: impl Into<String>)"),
        "{inputs}"
    );
    assert!(
        inputs.contains("impl rusma::WhereUnique for ItemWhereUniqueInput"),
        "{inputs}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn db_pull_keeps_indexes() {
    let dir = temp_dir("pull-index");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id    Int    @id @default(autoincrement())\n  email String @unique\n  name  String\n\n  @@index([name])\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();

    let output = run(&dir, &["migrate", "dev", "--name", "init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run(&dir, &["db", "pull"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let schema = fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap();
    assert!(schema.contains("@@index([name])"), "{schema}");
    // The unique constraint's backing index must stay a constraint, not turn
    // into a second @@index.
    assert!(schema.contains("@unique"), "{schema}");
    assert!(!schema.contains("@@index([email])"), "{schema}");

    let output = run(&dir, &["check"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migrate_reset_drops_tables_with_foreign_keys() {
    let dir = temp_dir("reset-sqlite");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id    Int    @id @default(autoincrement())\n  email String @unique\n  posts Post[]\n}\n\nmodel Post {\n  id       Int    @id @default(autoincrement())\n  title    String\n  author   User   @relation(fields: [authorId], references: [id], onDelete: Cascade)\n  authorId Int\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    let output = run(&dir, &["migrate", "dev", "--name", "init"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    db.execute("INSERT INTO \"User\" (\"email\") VALUES ('a@example.com')")
        .await
        .unwrap();
    db.execute(
        "INSERT INTO \"Post\" (\"title\", \"authorId\") SELECT 't', \"id\" FROM \"User\" LIMIT 1",
    )
    .await
    .unwrap();
    db.execute("CREATE VIEW \"UserView\" AS SELECT \"id\", \"email\" FROM \"User\"")
        .await
        .unwrap();
    drop(db);

    let output = run(&dir, &["migrate", "reset", "--yes"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let db = rusma::Client::connect(&db_url).await.expect("reconnect");
    let remaining: (i64,) = db
        .query_raw(
            "SELECT COUNT(*) FROM sqlite_master \
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remaining.0, 0, "reset must drop views as well as tables");
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migrate_reset_recreates_the_public_schema_on_postgres() {
    let Ok(url) = std::env::var("RUSMA_TEST_PG_URL") else {
        return;
    };
    let dir = temp_dir("reset-pg");
    fs::write(
        dir.join("rusma.toml"),
        format!("[database]\nurl = \"{url}\"\n"),
    )
    .unwrap();
    let client = rusma::Client::connect(&url).await.expect("connect");
    for statement in [
        "DROP VIEW IF EXISTS \"reset_probe_view\"",
        "DROP FUNCTION IF EXISTS \"reset_probe_fn\"()",
        "DROP TABLE IF EXISTS \"reset_probe\"",
    ] {
        client.execute(statement).await.unwrap();
    }
    client
        .execute("CREATE TABLE \"reset_probe\" (\"id\" INTEGER PRIMARY KEY)")
        .await
        .unwrap();
    client
        .execute("CREATE VIEW \"reset_probe_view\" AS SELECT 1 AS \"value\"")
        .await
        .unwrap();
    client
        .execute("CREATE FUNCTION \"reset_probe_fn\"() RETURNS integer LANGUAGE sql AS 'SELECT 1'")
        .await
        .unwrap();

    let output = run(&dir, &["migrate", "reset", "--yes"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let remaining: (i64,) = client
        .query_raw(
            "SELECT COUNT(*) FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_type = 'BASE TABLE'",
        )
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remaining.0, 0);
    let survived_view: (i64,) = client
        .query_raw(
            "SELECT COUNT(*) FROM information_schema.views \
             WHERE table_schema = 'public' AND table_name = 'reset_probe_view'",
        )
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(survived_view.0, 1, "reset must not drop unrelated views");
    let survived_function: (i64,) = client
        .query_raw(
            "SELECT COUNT(*) FROM pg_proc p \
             JOIN pg_namespace n ON n.oid = p.pronamespace \
             WHERE n.nspname = 'public' AND p.proname = 'reset_probe_fn'",
        )
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        survived_function.0, 1,
        "reset must not drop unrelated functions"
    );
    for statement in [
        "DROP VIEW IF EXISTS \"reset_probe_view\"",
        "DROP FUNCTION IF EXISTS \"reset_probe_fn\"()",
    ] {
        client.execute(statement).await.unwrap();
    }

    for statement in [
        "CREATE TABLE \"_rusma_migrations\" (\"id\" TEXT PRIMARY KEY, \"checksum\" TEXT NOT NULL, \"applied_at\" TEXT NOT NULL)",
        "CREATE TABLE \"_prisma_migrations\" (\"id\" TEXT PRIMARY KEY)",
    ] {
        client.execute(statement).await.unwrap();
    }
    let output = run(&dir, &["db", "pull"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let schema = fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap();
    assert!(!schema.contains("_rusma_migrations"), "{schema}");
    assert!(!schema.contains("_prisma_migrations"), "{schema}");
    for statement in [
        "DROP TABLE IF EXISTS \"_rusma_migrations\"",
        "DROP TABLE IF EXISTS \"_prisma_migrations\"",
    ] {
        client.execute(statement).await.unwrap();
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn migrate_dev_removes_a_migration_that_fails_to_apply() {
    let dir = temp_dir("failed-migration");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id    Int    @id @default(autoincrement())\n  email String @unique\n}\n",
    )
    .unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    let output = run(&dir, &["migrate", "dev", "--name", "init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(
        fs::read_dir(dir.join("prisma/migrations")).unwrap().count(),
        1
    );

    // The next change adds a required column without a default to a table
    // that already has a row, so SQLite refuses the ALTER TABLE.
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id    Int    @id @default(autoincrement())\n  email String @unique\n  age   Int\n}\n",
    )
    .unwrap();
    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let db = rusma::Client::connect(&db_url).await.expect("connect");
        db.execute("INSERT INTO \"User\" (\"email\") VALUES ('a@example.com')")
            .await
            .unwrap();
    });

    let output = run(&dir, &["migrate", "dev", "--name", "add-age"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    assert_eq!(
        fs::read_dir(dir.join("prisma/migrations")).unwrap().count(),
        1,
        "the failed migration must not leave a directory behind"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migrate_status_does_not_create_history_or_sqlite_file() {
    let dir = temp_dir("status-readonly");
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    let migration = dir.join("prisma/migrations/20260101000000_init");
    fs::create_dir_all(&migration).unwrap();
    fs::write(
        migration.join("migration.sql"),
        "CREATE TABLE \"User\" (\"id\" INTEGER PRIMARY KEY);\n",
    )
    .unwrap();

    let output = run(&dir, &["migrate", "status"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("pending  20260101000000_init"));
    assert!(stdout(&output).contains("0 applied"));
    assert!(
        !dir.join("dev.db").exists(),
        "status must not create a SQLite database file"
    );

    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    db.execute("CREATE TABLE \"Existing\" (\"id\" INTEGER PRIMARY KEY)")
        .await
        .unwrap();
    drop(db);
    let output = run(&dir, &["migrate", "status"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("0 applied"));

    let db = rusma::Client::connect(&db_url).await.expect("reconnect");
    let (count,): (i64,) = db
        .query_raw(
            "SELECT COUNT(*) FROM sqlite_master \
             WHERE type = 'table' AND name = '_rusma_migrations'",
        )
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(count, 0, "status must not create _rusma_migrations");
    drop(db);
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn migrate_status_understands_sqlite_url_forms() {
    let dir = temp_dir("status-urls");
    let output = run(&dir, &["init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run(&dir, &["migrate", "dev", "--name", "init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let migration = fs::read_dir(dir.join("prisma/migrations"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();

    for url in ["sqlite://dev.db", "sqlite:file:dev.db", "dev.db"] {
        let output = run(&dir, &["migrate", "status", "--database-url", url]);
        assert!(output.status.success(), "{url}: {}", stderr(&output));
        assert!(
            stdout(&output).contains(&format!("applied  {migration}")),
            "{url}: {}",
            stdout(&output)
        );
    }

    for url in [
        "sqlite://missing.db",
        "sqlite:file:missing_uri.db",
        "missing_bare.db",
    ] {
        let output = run(&dir, &["migrate", "status", "--database-url", url]);
        assert!(output.status.success(), "{url}: {}", stderr(&output));
        assert!(stdout(&output).contains("0 applied"), "{url}");
        let path = match url {
            "sqlite://missing.db" => "missing.db",
            "sqlite:file:missing_uri.db" => "missing_uri.db",
            _ => "missing_bare.db",
        };
        assert!(!dir.join(path).exists(), "{url} must not create {path}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_sql_rejects_unknown_provider() {
    let dir = temp_dir("import-provider");
    fs::write(
        dir.join("input.sql"),
        "CREATE TABLE \"Tag\" (\"id\" INTEGER PRIMARY KEY);",
    )
    .unwrap();
    let output = run(&dir, &["import", "sql", "input.sql", "--provider", "mysql"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("unsupported provider"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn generate_rejects_rust_identifier_collisions_without_writing_files() {
    let dir = temp_dir("name-collision");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id        Int @id\n  createdAt String\n  created_at String\n}\n",
    )
    .unwrap();
    let output = run(&dir, &["generate"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(stderr(&output).contains("createdAt"), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("created_at"),
        "{}",
        stderr(&output)
    );
    assert!(!dir.join("src/rusma").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn fmt_and_check_work_without_database_url() {
    let dir = temp_dir("nodb");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"${RUSMA_TEST_MISSING_URL}\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db { provider = \"sqlite\" }\n\nmodel User {\n  id Int @id\n}\n",
    )
    .unwrap();

    // No `.env`, and the URL variable is unset. Non-database commands must
    // still work.
    for command in ["fmt", "check"] {
        let output = Command::new(env!("CARGO_BIN_EXE_rusma"))
            .arg(command)
            .current_dir(&dir)
            .env_remove("RUSMA_TEST_MISSING_URL")
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", stderr(&output));
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_reads_the_schema_path_from_rusma_schema() {
    let dir = temp_dir("schema-env");
    fs::create_dir_all(dir.join("schemas")).unwrap();
    fs::write(
        dir.join("schemas/custom.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel Custom {\n  id Int @id\n}\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rusma"))
        .args(["check"])
        .current_dir(&dir)
        .env("RUSMA_SCHEMA", "schemas/custom.prisma")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_prisma_fails_when_prisma_is_missing() {
    let dir = temp_dir("prisma-missing");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id Int @id\n}\n",
    )
    .unwrap();
    let empty_path = temp_dir("prisma-missing-path");
    let output = Command::new(env!("CARGO_BIN_EXE_rusma"))
        .args(["check", "--prisma"])
        .current_dir(&dir)
        .env("PATH", &empty_path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("prisma was not found"),
        "{}",
        stderr(&output)
    );
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&empty_path);
}

#[cfg(windows)]
#[test]
fn check_prisma_runs_a_cmd_shim_on_path() {
    let dir = temp_dir("prisma-cmd");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id Int @id\n}\n",
    )
    .unwrap();
    let bin = dir.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let marker = dir.join("prisma-args.txt");
    fs::write(
        bin.join("prisma.cmd"),
        format!(
            "@echo off\r\necho %* > \"{}\"\r\nexit /b 0\r\n",
            marker.display()
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rusma"))
        .args(["check", "--prisma"])
        .current_dir(&dir)
        .env("PATH", &bin)
        .env("PATHEXT", ".CMD")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let args = fs::read_to_string(&marker).expect("prisma.cmd should run");
    assert!(args.contains("validate"), "{args}");
    assert!(args.contains("schema.prisma"), "{args}");
    let _ = fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn check_prisma_runs_cmd_shim_with_spaces_in_bin_and_schema_paths() {
    let dir = temp_dir("prisma-cmd-spaces");
    let schema_dir = dir.join("schema dir");
    fs::create_dir_all(&schema_dir).unwrap();
    let schema_path = schema_dir.join("schema file.prisma");
    fs::write(
        &schema_path,
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id Int @id\n}\n",
    )
    .unwrap();
    let bin = dir.join("bin with space");
    fs::create_dir_all(&bin).unwrap();
    let marker = dir.join("prisma-args.txt");
    fs::write(
        bin.join("prisma.cmd"),
        format!(
            "@echo off\r\necho %* > \"{}\"\r\nexit /b 0\r\n",
            marker.display()
        ),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rusma"))
        .args([
            "check",
            "--prisma",
            "--schema",
            "schema dir/schema file.prisma",
        ])
        .current_dir(&dir)
        .env("PATH", &bin)
        .env("PATHEXT", ".CMD")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let args = fs::read_to_string(&marker).expect("prisma.cmd should run");
    assert!(args.contains("validate"), "{args}");
    assert!(args.contains("schema dir"), "{args}");
    assert!(args.contains("schema file.prisma"), "{args}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn invalid_schema_exits_with_schema_code() {
    let dir = temp_dir("invalid");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db { provider = \"postgresql\" }\nmodel A { name String }\n",
    )
    .unwrap();
    let output = run(&dir, &["check"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(stderr(&output).contains("unique criterion"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn multiple_primary_keys_fail_check_generate_migrate_and_push() {
    let dir = temp_dir("multiple-pk");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id  Int @id\n  id2 Int @id\n}\n",
    )
    .unwrap();

    for args in [
        &["check"][..],
        &["generate"][..],
        &["migrate", "dev", "--name", "bad"][..],
        &["db", "push"][..],
    ] {
        let output = run(&dir, args);
        assert_eq!(
            output.status.code(),
            Some(3),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("RUS0144"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    assert!(!dir.join("src/rusma").exists());
    assert!(!dir.join("prisma/migrations").exists());
    assert!(!dir.join("dev.db").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn check_rejects_schemas_generate_rejects() {
    let dir = temp_dir("check-parity");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    let cases = [
        (
            "name collision",
            "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id        Int @id\n  createdAt String\n  created_at String\n}\n",
        ),
        (
            "view",
            "datasource db {\n  provider = \"sqlite\"\n}\n\nview ActiveUser {\n  id Int @unique\n}\n",
        ),
    ];
    for (label, schema) in cases {
        fs::write(dir.join("prisma/schema.prisma"), schema).unwrap();
        let check = run(&dir, &["check"]);
        assert_eq!(
            check.status.code(),
            Some(3),
            "{label} check: {}",
            stderr(&check)
        );
        let generate = run(&dir, &["generate"]);
        assert_eq!(
            generate.status.code(),
            Some(3),
            "{label} generate: {}",
            stderr(&generate)
        );
        assert!(!dir.join("src/rusma").exists(), "{label}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn value_flags_reject_missing_values() {
    let dir = temp_dir("flags");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id Int @id\n}\n",
    )
    .unwrap();
    let cases: &[&[&str]] = &[
        &["generate", "--out"],
        &["generate", "--out", ""],
        &["generate", "--out", "--schema", "prisma/schema.prisma"],
        &["generate", "--out="],
        &["check", "--schema"],
        &["fmt", "--schema"],
        &["migrate", "dev", "--name"],
        &[
            "migrate",
            "dev",
            "--name",
            "--schema",
            "prisma/schema.prisma",
        ],
        &["db", "push", "--database-url"],
        &["import", "sql", "input.sql", "--provider"],
        &["import", "sql", "input.sql", "--provider="],
    ];
    for args in cases {
        let output = run(&dir, args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("requires a value"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_paths_reject_project_root_and_outside_toml_paths() {
    let dir = temp_dir("root-path");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[generate]\nout = \"src/rusma\"\n\n[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id Int @id\n}\n",
    )
    .unwrap();
    for args in [
        &["generate", "--out", "."][..],
        &["generate", "--out", "./"][..],
        &["generate", "--out", "src/.."][..],
        &["generate", "--out=."][..],
        &["import", "sql", "input.sql", "--out", "."][..],
        &["check", "--schema", "."][..],
        &["fmt", "--schema", "."][..],
    ] {
        let output = run(&dir, args);
        assert_eq!(
            output.status.code(),
            Some(2),
            "{args:?}: {}",
            stderr(&output)
        );
        assert!(
            stderr(&output).contains("project root"),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    assert!(!dir.join("sql.rs").exists());
    assert!(!dir.join("mod.rs").exists());

    for toml in [
        "[generate]\nout = \"\"\n",
        "[generate]\nout = \".\"\n",
        "schema = \"src/..\"\n",
    ] {
        fs::write(dir.join("rusma.toml"), toml).unwrap();
        let output = run(&dir, &["generate"]);
        assert_eq!(output.status.code(), Some(2), "{toml}: {}", stderr(&output));
        assert!(!dir.join("sql.rs").exists(), "{toml}");
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn db_pull_missing_sqlite_file_does_not_create_database_or_touch_schema() {
    let dir = temp_dir("pull-missing");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:missing.db\"\n",
    )
    .unwrap();
    let original = "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel Keep {\n  id Int @id\n}\n";
    fs::write(dir.join("prisma/schema.prisma"), original).unwrap();
    let output = run(&dir, &["db", "pull"]);
    assert_eq!(output.status.code(), Some(4), "{}", stderr(&output));
    assert!(!dir.join("missing.db").exists());
    assert_eq!(
        fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap(),
        original
    );
    assert!(!dir.join("prisma/schema.prisma.bak").exists());

    let output = run(&dir, &["migrate", "deploy"]);
    assert_eq!(output.status.code(), Some(4), "{}", stderr(&output));
    assert!(!dir.join("missing.db").exists());
    let output = run(&dir, &["migrate", "reset", "--yes"]);
    assert_eq!(output.status.code(), Some(4), "{}", stderr(&output));
    assert!(!dir.join("missing.db").exists());
    let _ = fs::remove_dir_all(&dir);
}

async fn sqlite_with_table(dir: &Path) {
    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    db.execute("CREATE TABLE \"Keep\" (\"id\" INTEGER PRIMARY KEY, \"name\" TEXT NOT NULL)")
        .await
        .unwrap();
    drop(db);
}

#[tokio::test]
async fn db_pull_never_overwrites_existing_backups() {
    let dir = temp_dir("pull-backup");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    sqlite_with_table(&dir).await;
    let original = "original schema\n";
    fs::write(dir.join("prisma/schema.prisma"), original).unwrap();

    let output = run(&dir, &["db", "pull"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let backup = dir.join("prisma/schema.prisma.bak");
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    let first = fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap();
    assert!(first.contains("model Keep"), "{first}");

    let output = run(&dir, &["db", "pull"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&backup).unwrap(), original);
    assert_eq!(
        fs::read_to_string(dir.join("prisma/schema.prisma.bak.1")).unwrap(),
        first
    );
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn db_pull_aborts_when_the_backup_cannot_be_written() {
    let dir = temp_dir("pull-backup-fail");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    sqlite_with_table(&dir).await;
    let original = "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel Keep {\n  id Int @id\n}\n";
    fs::write(dir.join("prisma/schema.prisma"), original).unwrap();
    fs::create_dir_all(dir.join("prisma/schema.prisma.bak")).unwrap();

    let output = run(&dir, &["db", "pull"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("cannot back up"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap(),
        original
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_sql_rejects_unclosed_tables_and_non_public_schemas() {
    let dir = temp_dir("import-errors");
    fs::write(
        dir.join("input.sql"),
        "CREATE TABLE \"Broken\" (\"id\" INTEGER PRIMARY KEY",
    )
    .unwrap();
    let output = run(
        &dir,
        &[
            "import",
            "sql",
            "input.sql",
            "--provider",
            "sqlite",
            "--out",
            "out.prisma",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(stderr(&output).contains("closing"), "{}", stderr(&output));
    assert!(!dir.join("out.prisma").exists());

    fs::write(
        dir.join("input.sql"),
        "CREATE TABLE other.\"Tag\" (\"id\" INTEGER PRIMARY KEY);",
    )
    .unwrap();
    let output = run(
        &dir,
        &[
            "import",
            "sql",
            "input.sql",
            "--provider",
            "postgresql",
            "--out",
            "out.prisma",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(stderr(&output).contains("public"), "{}", stderr(&output));
    assert!(!dir.join("out.prisma").exists());

    // The generated schema is validated before the file is written.
    fs::write(
        dir.join("input.sql"),
        "CREATE TABLE \"Parent\" (\"id\" INTEGER PRIMARY KEY);\n\
         CREATE TABLE \"Child\" (\"id\" INTEGER PRIMARY KEY, \"parentId\" INTEGER NOT NULL REFERENCES \"Parent\"(\"missing\"));",
    )
    .unwrap();
    let output = run(
        &dir,
        &[
            "import",
            "sql",
            "input.sql",
            "--provider",
            "sqlite",
            "--out",
            "out.prisma",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(!dir.join("out.prisma").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_sql_accepts_public_qualified_postgres_names() {
    let dir = temp_dir("import-public");
    fs::write(
        dir.join("input.sql"),
        r#"
        CREATE TABLE public."User" ("id" INTEGER PRIMARY KEY, "email" TEXT NOT NULL UNIQUE);
        CREATE TABLE public."Post" (
            "id" INTEGER PRIMARY KEY,
            "authorId" INTEGER NOT NULL REFERENCES public."User"("id")
        );
        CREATE INDEX "Post_authorId_idx" ON public."Post" ("authorId");
        "#,
    )
    .unwrap();
    let output = run(
        &dir,
        &[
            "import",
            "sql",
            "input.sql",
            "--provider",
            "postgresql",
            "--out",
            "out.prisma",
        ],
    );
    assert!(output.status.success(), "{}", stderr(&output));
    let schema = fs::read_to_string(dir.join("out.prisma")).unwrap();
    assert!(schema.contains("model User"), "{schema}");
    assert!(schema.contains("model Post"), "{schema}");
    assert!(schema.contains("@@index([authorId]"), "{schema}");
    let output = run(&dir, &["check", "--schema", "out.prisma"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn import_sql_does_not_save_schema_that_fails_codegen() {
    let dir = temp_dir("import-codegen");
    fs::write(
        dir.join("input.sql"),
        "CREATE TABLE \"Item\" (\"id\" INTEGER PRIMARY KEY, \"and\" TEXT NOT NULL);",
    )
    .unwrap();
    let original = "original schema\n";
    fs::write(dir.join("out.prisma"), original).unwrap();
    let output = run(
        &dir,
        &[
            "import",
            "sql",
            "input.sql",
            "--provider",
            "sqlite",
            "--out",
            "out.prisma",
        ],
    );
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("code generation check failed"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(dir.join("out.prisma")).unwrap(),
        original
    );
    assert!(!dir.join("out.prisma.bak").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn db_pull_does_not_save_schema_that_fails_codegen() {
    let dir = temp_dir("pull-codegen");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    db.execute("CREATE TABLE \"Item\" (\"id\" INTEGER PRIMARY KEY, \"and\" TEXT NOT NULL)")
        .await
        .unwrap();
    drop(db);
    let original = "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel Keep {\n  id Int @id\n}\n";
    fs::write(dir.join("prisma/schema.prisma"), original).unwrap();

    let output = run(&dir, &["db", "pull"]);
    assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    assert!(
        stderr(&output).contains("code generation check failed"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(dir.join("prisma/schema.prisma")).unwrap(),
        original
    );
    assert!(!dir.join("prisma/schema.prisma.bak").exists());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn generate_cleans_temp_files_and_reports_partially_replaced_files() {
    let dir = temp_dir("generate-partial");
    fs::create_dir_all(dir.join("prisma")).unwrap();
    fs::write(
        dir.join("prisma/schema.prisma"),
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel User {\n  id Int @id\n}\n",
    )
    .unwrap();
    // A directory where a generated file should go makes the rename fail after
    // earlier files have already been replaced.
    fs::create_dir_all(dir.join("src/rusma/inputs.rs")).unwrap();

    let output = run(&dir, &["generate"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let error = stderr(&output);
    assert!(error.contains("already replaced"), "{error}");
    assert!(error.contains("sql.rs"), "{error}");

    let leftovers: Vec<String> = fs::read_dir(dir.join("src/rusma"))
        .unwrap()
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    assert!(dir.join("src/rusma/sql.rs").is_file());
    assert!(dir.join("src/rusma/models.rs").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn migrate_deploy_rejects_a_newer_database() {
    let dir = temp_dir("newer-database");
    let output = run(&dir, &["init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let output = run(&dir, &["migrate", "dev", "--name", "init"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let migrations = dir.join("prisma/migrations");
    let migration = fs::read_dir(&migrations)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let stored = dir.join("stored-migration");
    fs::rename(&migration, &stored).unwrap();

    let output = run(&dir, &["migrate", "deploy"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    let error = stderr(&output);
    assert!(error.contains("database has applied migration"), "{error}");
    assert!(error.contains("not embedded"), "{error}");

    fs::rename(&stored, &migration).unwrap();
    let output = run(&dir, &["migrate", "deploy"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(stdout(&output).contains("0 migration(s) applied"));

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn two_migrate_deploy_processes_apply_once() {
    use std::process::Stdio;

    let dir = temp_dir("two-deploy");
    fs::write(
        dir.join("rusma.toml"),
        "[database]\nurl = \"sqlite:dev.db\"\n",
    )
    .unwrap();
    let first_id = "20260101000000_a";
    let second_id = "20260101000001_b";
    for (id, table) in [(first_id, "table_a"), (second_id, "table_b")] {
        let migration = dir.join("prisma/migrations").join(id);
        fs::create_dir_all(&migration).unwrap();
        fs::write(
            migration.join("migration.sql"),
            format!("CREATE TABLE \"{table}\" (\"id\" INTEGER PRIMARY KEY);\n"),
        )
        .unwrap();
    }
    let db_url = format!(
        "sqlite:{}",
        dir.join("dev.db").to_string_lossy().replace('\\', "/")
    );
    let db = rusma::Client::connect(&db_url).await.expect("connect");
    let held = db.connection().await.expect("held connection");
    held.execute("BEGIN IMMEDIATE").await.unwrap();

    let first = Command::new(env!("CARGO_BIN_EXE_rusma"))
        .args(["migrate", "deploy"])
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let second = Command::new(env!("CARGO_BIN_EXE_rusma"))
        .args(["migrate", "deploy"])
        .current_dir(&dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    held.execute("ROLLBACK").await.unwrap();
    drop(held);
    db.close().await;

    let first = first.wait_with_output().unwrap();
    let second = second.wait_with_output().unwrap();
    assert!(first.status.success(), "{}", stderr(&first));
    assert!(second.status.success(), "{}", stderr(&second));
    let mut applied = Vec::new();
    for output in [&first, &second] {
        for line in stdout(output).lines() {
            if let Some(id) = line.strip_prefix("applied ") {
                applied.push(id.to_string());
            }
        }
    }
    applied.sort();
    assert_eq!(applied, [first_id, second_id], "{applied:?}");

    let db = rusma::Client::connect(&db_url).await.expect("reconnect");
    for table in ["table_a", "table_b"] {
        let (count,): (i64,) = db
            .query_raw("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?")
            .bind(table.to_string())
            .fetch_one()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(count, 1, "{table}");
    }
    let (history_count,): (i64,) = db
        .query_raw("SELECT COUNT(*) FROM \"_rusma_migrations\"")
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(history_count, 2);
    db.close().await;

    let _ = fs::remove_dir_all(&dir);
}
