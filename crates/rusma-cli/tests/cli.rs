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
    drop(db);

    let output = run(&dir, &["migrate", "reset", "--yes"]);
    assert!(output.status.success(), "{}", stderr(&output));

    let db = rusma::Client::connect(&db_url).await.expect("reconnect");
    let remaining: (i64,) = db
        .query_raw(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remaining.0, 0);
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
    client
        .execute("DROP TABLE IF EXISTS \"reset_probe\"")
        .await
        .unwrap();
    client
        .execute("CREATE TABLE \"reset_probe\" (\"id\" INTEGER PRIMARY KEY)")
        .await
        .unwrap();

    let output = run(&dir, &["migrate", "reset", "--yes"]);
    assert!(output.status.success(), "{}", stderr(&output));
    let remaining: (i64,) = client
        .query_raw(
            "SELECT COUNT(*) FROM information_schema.tables \
             WHERE table_schema = 'public'",
        )
        .fetch_one()
        .await
        .unwrap()
        .unwrap();
    assert_eq!(remaining.0, 0);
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
