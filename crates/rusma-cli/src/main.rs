mod config;
mod migrate;

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use config::Config;
use rusma_schema::Provider;
use rusma_schema::Schema;

/// Read a value flag, returning `Err` (handled as exit code 2) when the flag
/// is missing its value or the next argument is another flag.
fn value_arg(args: &[String], name: &str) -> Result<Option<String>, String> {
    let prefix = format!("{name}=");
    let mut position = 0;
    while position < args.len() {
        let arg = &args[position];
        if arg == name {
            let Some(value) = args.get(position + 1) else {
                return Err(format!("`{name}` requires a value"));
            };
            if value.is_empty() || value.starts_with('-') {
                return Err(format!("`{name}` requires a value"));
            }
            return Ok(Some(value.clone()));
        }
        if let Some(value) = arg.strip_prefix(&prefix) {
            if value.is_empty() || value.starts_with('-') {
                return Err(format!("`{name}` requires a value"));
            }
            return Ok(Some(value.to_string()));
        }
        position += 1;
    }
    Ok(None)
}

macro_rules! arg_value {
    ($args:expr, $name:expr) => {
        match value_arg($args, $name) {
            Ok(value) => value,
            Err(error) => {
                eprintln!("{error}");
                return 2;
            }
        }
    };
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = run(&args);
    std::process::exit(code);
}

fn run(args: &[String]) -> i32 {
    let Some(command) = args.first().map(String::as_str) else {
        print_help();
        return 0;
    };
    let rest = &args[1..];
    match command {
        "init" => cmd_init(rest),
        "generate" | "gen" => cmd_generate(rest),
        "fmt" | "format" => cmd_fmt(rest),
        "check" => cmd_check(rest),
        "migrate" => cmd_migrate(rest),
        "db" => cmd_db(rest),
        "import" => cmd_import(rest),
        "help" | "--help" | "-h" => {
            print_help();
            0
        }
        "version" | "--version" | "-V" => {
            println!("rusma {}", env!("CARGO_PKG_VERSION"));
            0
        }
        other => {
            eprintln!("unknown command `{other}`");
            print_help();
            1
        }
    }
}

fn print_help() {
    println!(
        "rusma {}\n\
         \n\
         Usage: rusma <command>\n\
         \n\
         Commands:\n\
           init                 create prisma/schema.prisma, rusma.toml and .env\n\
           generate             generate Rust types and client\n\
           fmt [--check]        format schema.prisma files\n\
           check                validate and check formatting\n\
           migrate dev --name   create and apply a migration\n\
           migrate deploy       apply pending migrations\n\
           migrate status       show applied and pending migrations\n\
           migrate reset --yes  drop all tables\n\
           db push              apply the schema without history\n\
           db pull              introspect the database into schema.prisma\n\
           import sql <file>    import CREATE TABLE statements\n\
         \n\
         Options:\n\
           --schema <path>      schema file\n\
           --out <dir>          generated code directory\n\
           --database-url <url> database connection URL",
        env!("CARGO_PKG_VERSION")
    );
}

fn cmd_init(args: &[String]) -> i32 {
    let provider = arg_value!(args, "--provider").unwrap_or_else(|| "sqlite".to_string());
    let provider = match provider.as_str() {
        "postgresql" | "postgres" => "postgresql",
        "sqlite" => "sqlite",
        other => {
            eprintln!("unsupported provider `{other}`");
            return 2;
        }
    };
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let schema_dir = root.join("prisma");
    if let Err(error) = fs::create_dir_all(&schema_dir) {
        eprintln!("cannot create {}: {error}", schema_dir.display());
        return 2;
    }
    let schema_path = schema_dir.join("schema.prisma");
    if !schema_path.exists() {
        let schema = format!(
            "datasource db {{\n  provider = \"{provider}\"\n}}\n\n\
             model User {{\n  id        Int      @id @default(autoincrement())\n  email     String   @unique\n  name      String?\n  createdAt DateTime @default(now())\n}}\n"
        );
        if let Err(error) = fs::write(&schema_path, schema) {
            eprintln!("cannot write schema: {error}");
            return 2;
        }
        println!("created {}", schema_path.display());
    } else {
        println!("kept {}", schema_path.display());
    }
    let config_path = root.join("rusma.toml");
    if !config_path.exists() {
        let config = "[generate]\nout = \"src/rusma\"\n\n[database]\nurl = \"${DATABASE_URL}\"\n";
        if let Err(error) = fs::write(&config_path, config) {
            eprintln!("cannot write rusma.toml: {error}");
            return 2;
        }
        println!("created {}", config_path.display());
    }
    let env_path = root.join(".env");
    if !env_path.exists() {
        let url = if provider == "sqlite" {
            "sqlite:./dev.db"
        } else {
            "postgresql://postgres:postgres@localhost:5432/rusma"
        };
        if let Err(error) = fs::write(&env_path, format!("DATABASE_URL={url}\n")) {
            eprintln!("cannot write .env: {error}");
            return 2;
        }
        println!("created {}", env_path.display());
    }
    println!("\nnext: rusma generate");
    0
}

fn load_config() -> Result<Config, i32> {
    Config::load(std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))).map_err(|error| {
        eprintln!("{error}");
        2
    })
}

fn cmd_generate(args: &[String]) -> i32 {
    let config = match load_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let schema_override = arg_value!(args, "--schema");
    let schema_path = match config.schema_path(schema_override.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let schema = match load_schema(&schema_path) {
        Ok(schema) => schema,
        Err(code) => return code,
    };
    let out_override = arg_value!(args, "--out");
    let out = match config.out_path(out_override.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let options = rusma_codegen::Options::new();
    let files = match rusma_codegen::generate(&schema, &options) {
        Ok(files) => files,
        Err(error) => {
            eprintln!("code generation failed: {error}");
            return 3;
        }
    };
    if let Err(error) = fs::create_dir_all(&out) {
        eprintln!("cannot create {}: {error}", out.display());
        return 2;
    }
    let mut staged = Vec::with_capacity(files.len());
    for (name, content) in &files {
        let path = out.join(name);
        let temp = path.with_extension("rs.tmp");
        if let Err(error) = fs::write(&temp, content) {
            for (temp, _) in &staged {
                let _ = fs::remove_file(temp);
            }
            let _ = fs::remove_file(&temp);
            eprintln!("cannot write {}: {error}", temp.display());
            return 2;
        }
        staged.push((temp, path));
    }
    for (index, (temp, path)) in staged.iter().enumerate() {
        if let Err(error) = fs::rename(temp, path) {
            let replaced: Vec<String> = staged[..index]
                .iter()
                .map(|(_, replaced)| replaced.display().to_string())
                .collect();
            for (remaining, _) in &staged[index..] {
                let _ = fs::remove_file(remaining);
            }
            if replaced.is_empty() {
                eprintln!("cannot replace {}: {error}", path.display());
            } else {
                eprintln!(
                    "cannot replace {}: {error}; already replaced: {}",
                    path.display(),
                    replaced.join(", ")
                );
            }
            return 2;
        }
        println!("wrote {}", path.display());
    }
    0
}

fn cmd_fmt(args: &[String]) -> i32 {
    let config = match load_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let schema_override = arg_value!(args, "--schema");
    let path = match config.schema_path(schema_override.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let check = has_flag(args, "--check");
    let files = if path.is_dir() {
        let mut files = Vec::new();
        collect_prisma(&path, &mut files);
        files
    } else {
        vec![path]
    };
    if files.is_empty() {
        eprintln!("no schema files found");
        return 3;
    }
    let mut needs_formatting = false;
    for file in files {
        let source = match fs::read_to_string(&file) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("cannot read {}: {error}", file.display());
                return 2;
            }
        };
        let schema = match rusma_schema::parse(&source) {
            Ok(schema) => schema,
            Err(error) => {
                eprintln!(
                    "{}:{}:{}: {} [{}]",
                    file.display(),
                    error.line,
                    error.col,
                    error.message,
                    error.code
                );
                return 3;
            }
        };
        let formatted = rusma_schema::format(&schema);
        if formatted == source {
            if !check {
                println!("{} is already formatted", file.display());
            }
        } else if check {
            eprintln!("{} needs formatting", file.display());
            needs_formatting = true;
        } else if let Err(error) = write_file_atomic(&file, formatted.as_bytes()) {
            eprintln!("cannot write {}: {error}", file.display());
            return 2;
        } else {
            println!("formatted {}", file.display());
        }
    }
    if needs_formatting { 1 } else { 0 }
}

fn cmd_check(args: &[String]) -> i32 {
    let config = match load_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let schema_override = arg_value!(args, "--schema");
    let path = match config.schema_path(schema_override.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let source = match fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("cannot read {}: {error}", path.display());
            return 2;
        }
    };
    let schema = match rusma_schema::parse_and_validate(&source) {
        Ok(schema) => schema,
        Err(errors) => {
            for error in errors {
                eprintln!(
                    "{}:{}:{}: {} [{}]",
                    path.display(),
                    error.line,
                    error.col,
                    error.message,
                    error.code
                );
            }
            return 3;
        }
    };
    if let Err(error) = rusma_codegen::check(&schema) {
        eprintln!("{}: {error}", path.display());
        return 3;
    }
    let formatted = rusma_schema::format(&schema);
    if formatted != source {
        eprintln!("{} is not formatted; run `rusma fmt`", path.display());
        return 1;
    }
    if has_flag(args, "--prisma") {
        match run_prisma_validate(&path) {
            Ok(()) => {}
            Err(PrismaError::Failed(status)) => {
                eprintln!("prisma validate failed with {status}");
                return 3;
            }
            Err(PrismaError::Unavailable(error)) => {
                eprintln!("could not run prisma: {error}");
                return 2;
            }
        }
    }
    println!("{} is valid and formatted", path.display());
    0
}

enum PrismaError {
    Unavailable(String),
    Failed(std::process::ExitStatus),
}

fn run_prisma_validate(path: &Path) -> Result<(), PrismaError> {
    let args = [
        std::ffi::OsStr::new("validate"),
        std::ffi::OsStr::new("--schema"),
        path.as_os_str(),
    ];
    let mut command = match prisma_command(&args) {
        Ok(command) => command,
        Err(error) => return Err(PrismaError::Unavailable(error)),
    };
    let status = command.status().map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            PrismaError::Unavailable("prisma was not found on PATH".to_string())
        } else {
            PrismaError::Unavailable(error.to_string())
        }
    })?;
    if status.success() {
        Ok(())
    } else {
        Err(PrismaError::Failed(status))
    }
}

#[cfg(windows)]
fn prisma_command(args: &[&std::ffi::OsStr]) -> Result<Command, String> {
    use std::os::windows::process::CommandExt;

    // npm installs `prisma.cmd` on Windows, which CreateProcess cannot run
    // directly. Find it on PATH and let cmd.exe execute the batch shim.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = std::env::var("PATHEXT")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| ".COM;.EXE;.BAT;.CMD".to_string());
    for directory in std::env::split_paths(&path) {
        for extension in extensions.split(';').filter(|ext| !ext.is_empty()) {
            let candidate = directory.join(format!("prisma{extension}"));
            if candidate.is_file() {
                let is_batch = extension.eq_ignore_ascii_case(".cmd")
                    || extension.eq_ignore_ascii_case(".bat")
                    || candidate.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat")
                    });
                if is_batch {
                    let mut command = Command::new("cmd");
                    // cmd.exe has its own quoting rules; the C runtime escaping
                    // `Command::arg` applies does not protect paths with spaces
                    // here. `/D` disables AutoRun, `/S` makes quote stripping
                    // predictable, and the outer quotes wrap the whole command.
                    let mut line = format!("/D /S /C \"{}", quote_cmd_arg(candidate.as_os_str()));
                    for arg in args {
                        line.push(' ');
                        line.push_str(&quote_cmd_arg(arg));
                    }
                    line.push('"');
                    command.raw_arg(line);
                    return Ok(command);
                }
                let mut command = Command::new(candidate);
                command.args(args);
                return Ok(command);
            }
        }
    }
    Err("prisma was not found on PATH".to_string())
}

#[cfg(windows)]
fn quote_cmd_arg(value: &std::ffi::OsStr) -> String {
    let text = value.to_string_lossy();
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for ch in text.chars() {
        if ch == '"' {
            quoted.push('"');
        } else {
            quoted.push(ch);
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(not(windows))]
fn prisma_command(args: &[&std::ffi::OsStr]) -> Result<Command, String> {
    let mut command = Command::new("prisma");
    command.args(args);
    Ok(command)
}

fn cmd_migrate(args: &[String]) -> i32 {
    let Some(subcommand) = args.first().map(String::as_str) else {
        eprintln!("usage: rusma migrate <dev|deploy|status|reset>");
        return 2;
    };
    let rest = &args[1..];
    let config = match load_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let schema_override = arg_value!(rest, "--schema");
    let schema_path = match config.schema_path(schema_override.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let url_override = arg_value!(rest, "--database-url");
    let url = url_override.or_else(|| config.url.clone());
    let Some(url) = url else {
        eprintln!("DATABASE_URL is not set");
        return 2;
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cannot start tokio: {error}");
            return 1;
        }
    };
    runtime.block_on(async {
        match subcommand {
            "dev" => migrate_dev(&config, &schema_path, &url, rest).await,
            "deploy" => migrate_deploy(&config, &url).await,
            "status" => migrate_status(&config, &url).await,
            "reset" => migrate_reset(&config, &schema_path, &url, rest).await,
            other => {
                eprintln!("unknown migrate subcommand `{other}`");
                2
            }
        }
    })
}

async fn migrate_dev(config: &Config, schema_path: &Path, url: &str, args: &[String]) -> i32 {
    let name = arg_value!(args, "--name").unwrap_or_else(|| "migration".to_string());
    let schema = match load_schema(schema_path) {
        Ok(schema) => schema,
        Err(code) => return code,
    };
    let provider = schema.provider().unwrap_or(Provider::Sqlite);
    let client = match rusma::Client::connect_with(url, config.client_options()).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("cannot connect: {error}");
            return 4;
        }
    };
    let current = match migrate::introspect(&client, provider).await {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("introspection failed: {error}");
            return 5;
        }
    };
    let desired = match migrate::tables_from_schema(&schema, provider) {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("schema error: {error}");
            return 3;
        }
    };
    let dialect = provider.as_str();
    let diff = migrate::diff(&current, &desired, dialect);
    for warning in &diff.warnings {
        eprintln!("warning: {warning}");
    }
    if diff.statements.is_empty() {
        println!("No schema changes.");
        return 0;
    }
    let statements = diff.statements;
    let (id, sql) = match migrate::write_migration(&config.root, &name, &statements) {
        Ok(migration) => migration,
        Err(error) => {
            eprintln!("cannot write migration: {error}");
            return 5;
        }
    };
    if let Err(error) = migrate::apply_migration(&client, &id, &sql).await {
        eprintln!("migration failed: {error}");
        // The migration never reached history, so leave no file behind for a
        // later deploy to pick up.
        if let Err(cleanup) = migrate::remove_migration(&config.root, &id) {
            eprintln!("cannot remove the unapplied migration {id}: {cleanup}");
        }
        return 5;
    }
    println!("Applied {id} ({} statements)", statements.len());
    0
}

async fn migrate_deploy(config: &Config, url: &str) -> i32 {
    if let Err(error) = require_sqlite_file(url) {
        eprintln!("cannot connect: {error}");
        return 4;
    }
    let client = match rusma::Client::connect_with(url, config.client_options()).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("cannot connect: {error}");
            return 4;
        }
    };
    let history = match migrate::migration_history(&client).await {
        Ok(history) => history,
        Err(error) => {
            eprintln!("cannot read migration history: {error}");
            return 5;
        }
    };
    let stored: BTreeMap<&str, &str> = history
        .iter()
        .map(|(id, checksum)| (id.as_str(), checksum.as_str()))
        .collect();
    let mut pending = Vec::new();
    for (id, directory) in migrate::migration_dirs(&config.root) {
        let sql = match fs::read_to_string(directory.join("migration.sql")) {
            Ok(sql) => sql,
            Err(error) => {
                eprintln!("cannot read {id}: {error}");
                return 5;
            }
        };
        if let Some(checksum) = stored.get(id.as_str()) {
            let current = migrate::checksum(&sql);
            if *checksum == current {
                continue;
            }
            if migrate::legacy_checksum_matches(checksum, &sql) {
                if let Err(error) = migrate::update_checksum(&client, &id, &current).await {
                    eprintln!("cannot upgrade the checksum for {id}: {error}");
                    return 5;
                }
                continue;
            }
            eprintln!("migration {id} was modified after it was applied");
            return 5;
        }
        pending.push((id, sql));
    }
    let mut count = 0;
    for (id, sql) in pending {
        if let Err(error) = migrate::apply_migration(&client, &id, &sql).await {
            eprintln!("failed to apply {id}: {error}");
            return 5;
        }
        println!("applied {id}");
        count += 1;
    }
    println!("{count} migration(s) applied.");
    0
}

fn looks_like_sqlite_url(url: &str) -> bool {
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

fn require_sqlite_file(url: &str) -> Result<(), String> {
    if let Some(path) = sqlite_file_path(url)
        && !path.exists()
    {
        return Err(format!(
            "SQLite database file {} does not exist",
            path.display()
        ));
    }
    Ok(())
}

fn sqlite_file_path(url: &str) -> Option<PathBuf> {
    if !looks_like_sqlite_url(url) || url.contains("mode=memory") {
        return None;
    }
    let options = <sqlx::sqlite::SqliteConnectOptions as std::str::FromStr>::from_str(url).ok()?;
    let filename = options.get_filename();
    let text = filename.to_string_lossy();
    if text.is_empty() || text == ":memory:" || text.starts_with("file:sqlx-in-memory-") {
        return None;
    }
    let raw = text.strip_prefix("file:").unwrap_or(&text);
    let raw = raw
        .strip_prefix("//localhost")
        .or_else(|| raw.strip_prefix("//"))
        .unwrap_or(raw);
    #[cfg(windows)]
    let raw = {
        let bytes = raw.as_bytes();
        if raw.starts_with('/')
            && bytes.get(1).is_some_and(u8::is_ascii_alphabetic)
            && bytes.get(2) == Some(&b':')
        {
            &raw[1..]
        } else {
            raw
        }
    };
    if raw.is_empty() {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

async fn migrate_status(config: &Config, url: &str) -> i32 {
    let missing_sqlite = sqlite_file_path(url).is_some_and(|path| !path.exists());
    let applied = if missing_sqlite {
        Vec::new()
    } else {
        let options = config.client_options().with_sqlite_read_only(true);
        let client = match rusma::Client::connect_with(url, options).await {
            Ok(client) => client,
            Err(error) => {
                eprintln!("cannot connect: {error}");
                return 4;
            }
        };
        match migrate::applied_migrations(&client).await {
            Ok(applied) => applied,
            Err(error) => {
                eprintln!("cannot read migration history: {error}");
                return 5;
            }
        }
    };
    for (id, _) in migrate::migration_dirs(&config.root) {
        if applied.contains(&id) {
            println!("applied  {id}");
        } else {
            println!("pending  {id}");
        }
    }
    println!("{} applied", applied.len());
    0
}

async fn migrate_reset(config: &Config, schema_path: &Path, url: &str, args: &[String]) -> i32 {
    if !has_flag(args, "--yes") {
        eprintln!("refusing to drop tables without --yes");
        return 2;
    }
    if let Err(error) = require_sqlite_file(url) {
        eprintln!("cannot connect: {error}");
        return 4;
    }
    let client = match rusma::Client::connect_with(url, config.client_options()).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("cannot connect: {error}");
            return 4;
        }
    };
    let dialect = client.dialect();
    let result = if dialect == rusma::Dialect::Sqlite {
        reset_sqlite(&client).await
    } else {
        // Enum types outlive the tables that used them. Without this, the next
        // `migrate dev` would try to `CREATE TYPE` a name that still exists.
        let enums = load_schema(schema_path)
            .map(|schema| {
                schema
                    .enums()
                    .map(|en| en.db_name().to_string())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        reset_postgres(&client, &enums).await
    };
    match result {
        Ok(()) => {
            println!("database reset");
            0
        }
        Err(error) => {
            eprintln!("reset failed: {error}");
            5
        }
    }
}

async fn reset_sqlite(client: &rusma::Client) -> Result<(), String> {
    // Dropping a parent table with rows still referencing it fails unless the
    // foreign key checks are deferred to commit time, when every table is gone.
    let transaction = client.begin().await.map_err(|error| error.to_string())?;
    transaction
        .execute("PRAGMA defer_foreign_keys = ON")
        .await
        .map_err(|error| error.to_string())?;
    let objects: Vec<(String, String)> = transaction
        .query_raw(
            "SELECT type, name FROM sqlite_master \
             WHERE type IN ('table', 'view') AND name NOT LIKE 'sqlite_%'",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    for (_, name) in objects.iter().filter(|(kind, _)| kind == "view") {
        transaction
            .execute(&format!(
                "DROP VIEW IF EXISTS \"{}\"",
                name.replace('"', "\"\"")
            ))
            .await
            .map_err(|error| format!("cannot drop view {name}: {error}"))?;
    }
    for (_, name) in objects.iter().filter(|(kind, _)| kind == "table") {
        transaction
            .execute(&format!(
                "DROP TABLE IF EXISTS \"{}\"",
                name.replace('"', "\"\"")
            ))
            .await
            .map_err(|error| format!("cannot drop table {name}: {error}"))?;
    }
    transaction
        .commit()
        .await
        .map_err(|error| error.to_string())
}

async fn reset_postgres(client: &rusma::Client, enums: &[String]) -> Result<(), String> {
    // Drop only base tables in `public` (including the migration history)
    // instead of recreating the schema, which would destroy views, functions,
    // extensions, ownership, and grants that are not Rusma's.
    let transaction = client.begin().await.map_err(|error| error.to_string())?;
    let tables: Vec<(String,)> = transaction
        .query_raw(
            "SELECT tablename FROM pg_tables \
             WHERE schemaname = 'public' AND tablename <> 'spatial_ref_sys'",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    for (name,) in tables {
        transaction
            .execute(&format!(
                "DROP TABLE IF EXISTS \"public\".\"{}\" CASCADE",
                name.replace('"', "\"\"")
            ))
            .await
            .map_err(|error| format!("cannot drop table {name}: {error}"))?;
    }
    for name in enums {
        transaction
            .execute(&format!(
                "DROP TYPE IF EXISTS \"public\".\"{}\" CASCADE",
                name.replace('"', "\"\"")
            ))
            .await
            .map_err(|error| format!("cannot drop enum type {name}: {error}"))?;
    }
    transaction
        .commit()
        .await
        .map_err(|error| error.to_string())
}

fn cmd_db(args: &[String]) -> i32 {
    let Some(subcommand) = args.first().map(String::as_str) else {
        eprintln!("usage: rusma db <push|pull>");
        return 2;
    };
    let rest = &args[1..];
    let config = match load_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let schema_override = arg_value!(rest, "--schema");
    let schema_path = match config.schema_path(schema_override.as_deref()) {
        Ok(path) => path,
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let url_override = arg_value!(rest, "--database-url");
    let url = url_override.or_else(|| config.url.clone());
    let Some(url) = url else {
        eprintln!("DATABASE_URL is not set");
        return 2;
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cannot start tokio: {error}");
            return 1;
        }
    };
    runtime.block_on(async {
        match subcommand {
            "push" => db_push(&config, &schema_path, &url).await,
            "pull" => db_pull(&config, &schema_path, &url).await,
            other => {
                eprintln!("unknown db subcommand `{other}`");
                2
            }
        }
    })
}

async fn db_push(config: &Config, schema_path: &Path, url: &str) -> i32 {
    let schema = match load_schema(schema_path) {
        Ok(schema) => schema,
        Err(code) => return code,
    };
    let provider = schema.provider().unwrap_or(Provider::Sqlite);
    let client = match rusma::Client::connect_with(url, config.client_options()).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("cannot connect: {error}");
            return 4;
        }
    };
    let current = match migrate::introspect(&client, provider).await {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("introspection failed: {error}");
            return 5;
        }
    };
    let desired = match migrate::tables_from_schema(&schema, provider) {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("schema error: {error}");
            return 3;
        }
    };
    let diff = migrate::diff(&current, &desired, provider.as_str());
    for warning in &diff.warnings {
        eprintln!("warning: {warning}");
    }
    let transaction = match client.begin().await {
        Ok(transaction) => transaction,
        Err(error) => {
            eprintln!("cannot begin transaction: {error}");
            return 5;
        }
    };
    if let Err(error) = migrate::apply_statements(&transaction, &diff.statements).await {
        eprintln!("push failed: {error}");
        let _ = transaction.rollback().await;
        return 5;
    }
    if let Err(error) = transaction.commit().await {
        eprintln!("cannot commit: {error}");
        return 5;
    }
    println!("Applied {} statement(s).", diff.statements.len());
    0
}

async fn db_pull(config: &Config, schema_path: &Path, url: &str) -> i32 {
    if let Err(error) = require_sqlite_file(url) {
        eprintln!("cannot connect: {error}");
        return 4;
    }
    let options = config.client_options().with_sqlite_read_only(true);
    let client = match rusma::Client::connect_with(url, options).await {
        Ok(client) => client,
        Err(error) => {
            eprintln!("cannot connect: {error}");
            return 4;
        }
    };
    let provider = if client.dialect() == rusma::Dialect::Sqlite {
        Provider::Sqlite
    } else {
        Provider::Postgresql
    };
    let tables = match migrate::introspect(&client, provider).await {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("introspection failed: {error}");
            return 5;
        }
    };
    let generated = rusma_schema::import::to_prisma_schema(&tables, provider.as_str());
    write_schema(schema_path, &generated)
}

fn cmd_import(args: &[String]) -> i32 {
    let Some(kind) = args.first().map(String::as_str) else {
        eprintln!("usage: rusma import sql <file>");
        return 2;
    };
    if kind != "sql" {
        eprintln!("only `import sql` is supported");
        return 2;
    }
    let Some(file) = args.get(1) else {
        eprintln!("usage: rusma import sql <file>");
        return 2;
    };
    let provider = arg_value!(args, "--provider").unwrap_or_else(|| "sqlite".to_string());
    let provider = match provider.as_str() {
        "postgresql" | "postgres" => "postgresql",
        "sqlite" => "sqlite",
        other => {
            eprintln!("unsupported provider `{other}`");
            return 2;
        }
    };
    let out_override = arg_value!(args, "--out");
    let config = match load_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let out = match config.out_path(out_override.as_deref()) {
        Ok(path) if out_override.is_some() => path,
        Ok(_) => config.schema.clone(),
        Err(error) => {
            eprintln!("{error}");
            return 2;
        }
    };
    let source = match fs::read_to_string(file) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("cannot read {file}: {error}");
            return 2;
        }
    };
    let tables = match rusma_schema::import::parse_sql(&source) {
        Ok(tables) => tables,
        Err(error) => {
            eprintln!("SQL parse error: {error}");
            return 3;
        }
    };
    let generated = rusma_schema::import::to_prisma_schema(&tables, provider);
    write_schema(&out, &generated)
}

fn write_schema(path: &Path, generated: &str) -> i32 {
    let schema = match rusma_schema::parse_and_validate(generated) {
        Ok(schema) => schema,
        Err(errors) => {
            for error in errors {
                eprintln!(
                    "{}:{}:{}: {} [{}]",
                    path.display(),
                    error.line,
                    error.col,
                    error.message,
                    error.code
                );
            }
            return 3;
        }
    };
    if let Err(error) = rusma_codegen::check(&schema) {
        eprintln!("{}: code generation check failed: {error}", path.display());
        return 3;
    }
    let formatted = rusma_schema::format(&schema);
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(error) = fs::create_dir_all(parent)
    {
        eprintln!("cannot create {}: {error}", parent.display());
        return 2;
    }
    if path.exists() {
        match write_backup(path) {
            Ok(backup) => println!("backup written to {}", backup.display()),
            Err(error) => {
                eprintln!("cannot back up {}: {error}", path.display());
                return 2;
            }
        }
    }
    if let Err(error) = write_file_atomic(path, formatted.as_bytes()) {
        eprintln!("cannot write {}: {error}", path.display());
        return 2;
    }
    println!("wrote {}", path.display());
    0
}

fn write_backup(path: &Path) -> Result<PathBuf, String> {
    let data = fs::read(path).map_err(|error| error.to_string())?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "schema path has no file name".to_string())?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    for index in 0..1000 {
        let name = if index == 0 {
            format!("{file_name}.bak")
        } else {
            format!("{file_name}.bak.{index}")
        };
        let candidate = parent.join(name);
        if candidate.exists() {
            if candidate.is_dir() {
                return Err(format!("{} is a directory", candidate.display()));
            }
            continue;
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                if let Err(error) = file.write_all(&data) {
                    let _ = fs::remove_file(&candidate);
                    return Err(error.to_string());
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if candidate.is_dir() {
                    return Err(format!("{} is a directory", candidate.display()));
                }
                continue;
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("too many backup files already exist".to_string())
}

fn write_file_atomic(path: &Path, content: &[u8]) -> Result<(), String> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| "path has no file name".to_string())?;
    let temp = parent.join(format!(".{file_name}.{}.tmp", std::process::id()));
    if let Err(error) = fs::write(&temp, content) {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error.to_string());
    }
    Ok(())
}

fn load_schema(path: &Path) -> Result<Schema, i32> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(error) => {
            eprintln!("cannot read {}: {error}", path.display());
            return Err(2);
        }
    };
    match rusma_schema::parse_and_validate(&source) {
        Ok(schema) => Ok(schema),
        Err(errors) => {
            for error in errors {
                eprintln!(
                    "{}:{}:{}: {} [{}]",
                    path.display(),
                    error.line,
                    error.col,
                    error.message,
                    error.code
                );
            }
            Err(3)
        }
    }
}

fn collect_prisma(directory: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if matches!(name, "target" | ".git" | "node_modules") {
                continue;
            }
            collect_prisma(&path, out);
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("prisma") {
            out.push(path);
        }
    }
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| arg == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_file_atomic_removes_the_temp_file_when_rename_fails() {
        let dir = std::env::temp_dir().join(format!(
            "rusma-atomic-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&dir).unwrap();
        // Renaming a file over a directory fails on every supported platform.
        let target = dir.join("target");
        fs::create_dir_all(&target).unwrap();

        assert!(write_file_atomic(&target, b"content").is_err());
        let leftovers: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "{leftovers:?}");
        let _ = fs::remove_dir_all(&dir);
    }
}
