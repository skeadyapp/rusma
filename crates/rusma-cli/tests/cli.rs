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
