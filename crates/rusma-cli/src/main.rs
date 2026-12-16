mod config;
mod migrate;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use config::Config;
use rusma_schema::{Provider, Schema};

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
    let provider = value_arg(args, "--provider").unwrap_or_else(|| "sqlite".to_string());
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
    let schema_path = config.schema_path(value_arg(args, "--schema").as_deref());
    let schema = match load_schema(&schema_path) {
        Ok(schema) => schema,
        Err(code) => return code,
    };
    let out = value_arg(args, "--out")
        .map(|value| config.root.join(value))
        .unwrap_or_else(|| config.out.clone());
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
            eprintln!("cannot write {}: {error}", temp.display());
            return 2;
        }
        staged.push((temp, path));
    }
    for (temp, path) in staged {
        if let Err(error) = fs::rename(&temp, &path) {
            eprintln!("cannot replace {}: {error}", path.display());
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
    let path = config.schema_path(value_arg(args, "--schema").as_deref());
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
        } else if let Err(error) = fs::write(&file, formatted) {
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
    let path = config.schema_path(value_arg(args, "--schema").as_deref());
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
    let formatted = rusma_schema::format(&schema);
    if formatted != source {
        eprintln!("{} is not formatted; run `rusma fmt`", path.display());
        return 1;
    }
    if has_flag(args, "--prisma") {
        match Command::new("prisma")
            .arg("validate")
            .arg("--schema")
            .arg(&path)
            .status()
        {
            Ok(status) if status.success() => {}
            Ok(status) => {
                eprintln!("prisma validate failed with {status}");
                return 3;
            }
            Err(error) => {
                eprintln!("could not run prisma: {error}");
                return 3;
            }
        }
    }
    println!("{} is valid and formatted", path.display());
    0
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
    let schema_path = config.schema_path(value_arg(rest, "--schema").as_deref());
    let url = value_arg(rest, "--database-url").or_else(|| config.url.clone());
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
            "reset" => migrate_reset(&config, &url, rest).await,
            other => {
                eprintln!("unknown migrate subcommand `{other}`");
                2
            }
        }
    })
}

async fn migrate_dev(config: &Config, schema_path: &Path, url: &str, args: &[String]) -> i32 {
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
    let name = value_arg(args, "--name").unwrap_or_else(|| "migration".to_string());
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

async fn migrate_reset(config: &Config, url: &str, args: &[String]) -> i32 {
    if !has_flag(args, "--yes") {
        eprintln!("refusing to drop tables without --yes");
        return 2;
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
        reset_postgres(&client).await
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
    let tables: Vec<(String,)> = transaction
        .query_raw("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    for (name,) in tables {
        transaction
            .execute(&format!(
                "DROP TABLE IF EXISTS \"{}\"",
                name.replace('"', "\"\"")
            ))
            .await
            .map_err(|error| format!("cannot drop {name}: {error}"))?;
    }
    transaction
        .commit()
        .await
        .map_err(|error| error.to_string())
}

async fn reset_postgres(client: &rusma::Client) -> Result<(), String> {
    // sqlx prepares statements, so the two commands must be sent separately.
    let transaction = client.begin().await.map_err(|error| error.to_string())?;
    transaction
        .execute("DROP SCHEMA public CASCADE")
        .await
        .map_err(|error| error.to_string())?;
    transaction
        .execute("CREATE SCHEMA public")
        .await
        .map_err(|error| error.to_string())?;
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
    let schema_path = config.schema_path(value_arg(rest, "--schema").as_deref());
    let url = value_arg(rest, "--database-url").or_else(|| config.url.clone());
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
    let client = match rusma::Client::connect_with(url, config.client_options()).await {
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
    let provider = value_arg(args, "--provider").unwrap_or_else(|| "sqlite".to_string());
    let provider = match provider.as_str() {
        "postgresql" | "postgres" => "postgresql",
        "sqlite" => "sqlite",
        other => {
            eprintln!("unsupported provider `{other}`");
            return 2;
        }
    };
    let generated = rusma_schema::import::to_prisma_schema(&tables, provider);
    let config = match load_config() {
        Ok(config) => config,
        Err(code) => return code,
    };
    let out = value_arg(args, "--out")
        .map(|value| config.root.join(value))
        .unwrap_or_else(|| config.schema.clone());
    write_schema(&out, &generated)
}

fn write_schema(path: &Path, generated: &str) -> i32 {
    let formatted = rusma_schema::parse(generated)
        .map(|schema| rusma_schema::format(&schema))
        .unwrap_or_else(|_| generated.to_string());
    if let Some(parent) = path.parent()
        && let Err(error) = fs::create_dir_all(parent)
    {
        eprintln!("cannot create {}: {error}", parent.display());
        return 2;
    }
    if path.exists() {
        let backup = path.with_extension("prisma.bak");
        let _ = fs::copy(path, &backup);
        println!("backup written to {}", backup.display());
    }
    if let Err(error) = fs::write(path, formatted) {
        eprintln!("cannot write {}: {error}", path.display());
        return 2;
    }
    println!("wrote {}", path.display());
    0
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

fn value_arg(args: &[String], name: &str) -> Option<String> {
    let mut position = 0;
    while position < args.len() {
        if args[position] == name && position + 1 < args.len() {
            return Some(args[position + 1].clone());
        }
        if let Some(value) = args[position].strip_prefix(&format!("{name}=")) {
            return Some(value.to_string());
        }
        position += 1;
    }
    None
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| arg == name)
}
