//! Schema diffing, introspection and migration application.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use rusma::Client;
use rusma_schema::ddl::{Column, ColumnType, ForeignKey, Index, Table, quote};
use rusma_schema::{Expr, Field, Model, Provider, Schema};

pub fn tables_from_schema(schema: &Schema, provider: Provider) -> Result<Vec<Table>, String> {
    let mut tables = Vec::new();
    for model in schema.models() {
        tables.push(table_from_model(model, schema, provider)?);
    }
    Ok(tables)
}

fn table_from_model(model: &Model, schema: &Schema, provider: Provider) -> Result<Table, String> {
    let mut columns = Vec::new();
    for field in &model.fields {
        if schema.model(&field.ty.base).is_some() {
            continue;
        }
        let ty = if field.is_list() && provider == Provider::Postgresql {
            ColumnType::Array(Box::new(column_type(field, schema, provider)))
        } else {
            column_type(field, schema, provider)
        };
        let auto_increment = matches!(
            field
                .attribute("default")
                .and_then(|attribute| attribute.args.first())
                .map(|arg| &arg.value),
            Some(Expr::Func(name, _)) if name == "autoincrement"
        );
        columns.push(Column {
            name: field.db_name().to_string(),
            ty,
            nullable: field.is_optional(),
            default: column_default(field),
            auto_increment,
        });
    }

    let primary_key: Vec<String> = model
        .id_fields()
        .iter()
        .map(|field| field.db_name().to_string())
        .collect();

    let mut unique: Vec<Vec<String>> = Vec::new();
    for criterion in model.unique_criteria() {
        let names: Vec<String> = criterion
            .iter()
            .map(|field| field.db_name().to_string())
            .collect();
        if names == primary_key {
            continue;
        }
        if !unique.contains(&names) {
            unique.push(names);
        }
    }

    let mut foreign_keys = Vec::new();
    for field in &model.fields {
        let Some(target) = schema.model(&field.ty.base) else {
            continue;
        };
        let Some(attribute) = field.attribute("relation") else {
            continue;
        };
        let Some(Expr::Array(fields)) = attribute.arg_value("fields") else {
            continue;
        };
        let Some(Expr::Array(references)) = attribute.arg_value("references") else {
            continue;
        };
        let columns = fields
            .iter()
            .filter_map(|item| match item {
                Expr::Ident(name) => model.field(name).map(|field| field.db_name().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let ref_columns = references
            .iter()
            .filter_map(|item| match item {
                Expr::Ident(name) => target.field(name).map(|field| field.db_name().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>();
        if columns.is_empty() || ref_columns.is_empty() {
            continue;
        }
        let on_delete = attribute
            .arg_value("onDelete")
            .and_then(|value| match value {
                Expr::Ident(value) => Some(value.clone()),
                _ => None,
            });
        foreign_keys.push(ForeignKey {
            columns,
            ref_table: target.db_name().to_string(),
            ref_columns,
            on_delete,
        });
    }

    let mut indexes = Vec::new();
    for attribute in &model.attributes {
        if attribute.name != "index" {
            continue;
        }
        let Some(Expr::Array(items)) = attribute.fields_arg() else {
            continue;
        };
        let columns: Vec<String> = items
            .iter()
            .filter_map(|item| match item {
                Expr::Ident(name) => model.field(name).map(|field| field.db_name().to_string()),
                _ => None,
            })
            .collect();
        if columns.is_empty() {
            continue;
        }
        let name = attribute
            .arg_value("map")
            .and_then(|value| match value {
                Expr::String(value) => Some(value.clone()),
                _ => None,
            })
            .unwrap_or_else(|| format!("{}_{}_idx", model.db_name(), columns.join("_")));
        indexes.push(Index {
            name,
            columns,
            unique: false,
        });
    }

    Ok(Table {
        name: model.db_name().to_string(),
        columns,
        primary_key,
        unique,
        foreign_keys,
        indexes,
    })
}

fn column_type(field: &Field, schema: &Schema, provider: Provider) -> ColumnType {
    if schema.enum_def(&field.ty.base).is_some() {
        return ColumnType::Text;
    }
    if let Some(native) = field
        .attributes
        .iter()
        .find_map(|attribute| attribute.name.strip_prefix("db."))
    {
        return match native {
            "Uuid" => ColumnType::Uuid,
            "Text" | "VarChar" | "Char" | "Citext" | "Xml" | "Inet" | "Cidr" | "MacAddr" => {
                ColumnType::Text
            }
            "Json" => ColumnType::Json,
            "JsonB" => ColumnType::Jsonb,
            "ByteA" => ColumnType::Bytes,
            "Timestamp" | "Timestamptz" => ColumnType::DateTime,
            "Date" => ColumnType::Date,
            "Time" | "Timetz" => ColumnType::Time,
            "Decimal" | "Numeric" | "Money" => ColumnType::Decimal,
            "Boolean" => ColumnType::Boolean,
            "Int" | "Integer" | "Int4" | "SmallInt" | "Int2" | "Oid" => ColumnType::Integer,
            "BigInt" | "Int8" => ColumnType::BigInt,
            "Real" | "Float4" => ColumnType::Real,
            "DoublePrecision" | "Float8" => ColumnType::Double,
            "Blob" | "Bytes" => ColumnType::Bytes,
            _ => ColumnType::Unsupported(native.to_string()),
        };
    }
    match field.ty.base.as_str() {
        "String" => ColumnType::Text,
        "Boolean" => ColumnType::Boolean,
        "Int" => ColumnType::Integer,
        "BigInt" => ColumnType::BigInt,
        "Float" => ColumnType::Double,
        "Decimal" => ColumnType::Decimal,
        "DateTime" => ColumnType::DateTime,
        "Json" => {
            if provider == Provider::Postgresql {
                ColumnType::Jsonb
            } else {
                ColumnType::Json
            }
        }
        "Bytes" => ColumnType::Bytes,
        "Uuid" => ColumnType::Uuid,
        other => ColumnType::Unsupported(other.to_string()),
    }
}

fn column_default(field: &Field) -> Option<String> {
    if field.has_attribute("updatedAt") {
        return Some("CURRENT_TIMESTAMP".into());
    }
    let attribute = field.attribute("default")?;
    let value = attribute.args.first().map(|arg| &arg.value)?;
    match value {
        Expr::Func(name, args) => match name.as_str() {
            "now" => Some("CURRENT_TIMESTAMP".into()),
            "autoincrement" | "uuid" | "cuid" | "nanoid" => None,
            "dbgenerated" => match args.first() {
                Some(Expr::String(value)) => Some(value.clone()),
                _ => None,
            },
            _ => None,
        },
        Expr::String(value) => Some(format!("'{}'", value.replace('\'', "''"))),
        Expr::Number(value) => Some(value.clone()),
        Expr::Bool(value) => Some(if *value {
            "true".into()
        } else {
            "false".into()
        }),
        Expr::Ident(value) => Some(format!("'{}'", value.replace('\'', "''"))),
        _ => None,
    }
}

pub async fn introspect(client: &Client, provider: Provider) -> Result<Vec<Table>, String> {
    match provider {
        Provider::Sqlite => introspect_sqlite(client).await,
        Provider::Postgresql => introspect_postgres(client).await,
    }
}

async fn introspect_sqlite(client: &Client) -> Result<Vec<Table>, String> {
    let rows: Vec<(String, Option<String>)> = client
        .query_raw(
            "SELECT name, sql FROM sqlite_master \
             WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_rusma_%'",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    let mut tables = Vec::new();
    for (_, sql) in rows {
        let Some(sql) = sql else {
            continue;
        };
        let parsed = rusma_schema::import::parse_sql(&sql)?;
        tables.extend(parsed);
    }
    Ok(tables)
}

async fn introspect_postgres(client: &Client) -> Result<Vec<Table>, String> {
    let columns: Vec<(String, String, String, String, Option<String>)> = client
        .query_raw(
            "SELECT table_name, column_name, data_type, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE table_schema = 'public' \
             ORDER BY table_name, ordinal_position",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;

    let mut tables: BTreeMap<String, Table> = BTreeMap::new();
    for (table_name, column_name, data_type, is_nullable, default) in columns {
        let entry = tables.entry(table_name.clone()).or_insert_with(|| Table {
            name: table_name.clone(),
            columns: Vec::new(),
            primary_key: Vec::new(),
            unique: Vec::new(),
            foreign_keys: Vec::new(),
            indexes: Vec::new(),
        });
        let auto_increment = default
            .as_deref()
            .is_some_and(|value| value.contains("nextval"));
        entry.columns.push(Column {
            name: column_name,
            ty: postgres_type(&data_type),
            nullable: is_nullable == "YES",
            default: if auto_increment { None } else { default },
            auto_increment,
        });
    }

    let primary: Vec<(String, String)> = client
        .query_raw(
            "SELECT tc.table_name, kcu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
             WHERE tc.constraint_type = 'PRIMARY KEY' AND tc.table_schema = 'public' \
             ORDER BY tc.table_name, kcu.ordinal_position",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    for (table, column) in primary {
        if let Some(table) = tables.get_mut(&table) {
            table.primary_key.push(column);
        }
    }

    let unique: Vec<(String, String, String)> = client
        .query_raw(
            "SELECT tc.table_name, tc.constraint_name, kcu.column_name \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
             WHERE tc.constraint_type = 'UNIQUE' AND tc.table_schema = 'public' \
             ORDER BY tc.table_name, tc.constraint_name, kcu.ordinal_position",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    let mut unique_map: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for (table, constraint, column) in unique {
        unique_map
            .entry((table, constraint))
            .or_default()
            .push(column);
    }
    for ((table, _), columns) in unique_map {
        if let Some(table) = tables.get_mut(&table)
            && columns != table.primary_key
            && !table.unique.contains(&columns)
        {
            table.unique.push(columns);
        }
    }

    let foreign: Vec<(String, String, String, String, String, Option<String>)> = client
        .query_raw(
            "SELECT tc.table_name, tc.constraint_name, kcu.column_name, \
                    ccu.table_name AS ref_table, ccu.column_name AS ref_column, rc.delete_rule \
             FROM information_schema.table_constraints tc \
             JOIN information_schema.key_column_usage kcu \
               ON tc.constraint_name = kcu.constraint_name AND tc.table_schema = kcu.table_schema \
             JOIN information_schema.constraint_column_usage ccu \
               ON ccu.constraint_name = tc.constraint_name AND ccu.constraint_schema = tc.table_schema \
             LEFT JOIN information_schema.referential_constraints rc \
               ON rc.constraint_name = tc.constraint_name AND rc.constraint_schema = tc.table_schema \
             WHERE tc.constraint_type = 'FOREIGN KEY' AND tc.table_schema = 'public' \
             ORDER BY tc.table_name, tc.constraint_name, kcu.ordinal_position",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    let mut foreign_map: BTreeMap<(String, String), ForeignKey> = BTreeMap::new();
    for (table, constraint, column, ref_table, ref_column, action) in foreign {
        let entry = foreign_map
            .entry((table, constraint))
            .or_insert_with(|| ForeignKey {
                columns: Vec::new(),
                ref_table,
                ref_columns: Vec::new(),
                on_delete: action.clone(),
            });
        entry.columns.push(column);
        entry.ref_columns.push(ref_column);
    }
    for ((table, _), foreign_key) in foreign_map {
        if let Some(table) = tables.get_mut(&table) {
            table.foreign_keys.push(foreign_key);
        }
    }

    Ok(tables.into_values().collect())
}

fn postgres_type(data_type: &str) -> ColumnType {
    match data_type {
        "text" | "character varying" | "character" | "citext" | "name" => ColumnType::Text,
        "smallint" | "integer" => ColumnType::Integer,
        "bigint" => ColumnType::BigInt,
        "boolean" => ColumnType::Boolean,
        "timestamp with time zone" | "timestamp without time zone" => ColumnType::DateTime,
        "date" => ColumnType::Date,
        "time with time zone" | "time without time zone" => ColumnType::Time,
        "json" => ColumnType::Json,
        "jsonb" => ColumnType::Jsonb,
        "bytea" => ColumnType::Bytes,
        "uuid" => ColumnType::Uuid,
        "numeric" | "decimal" | "money" => ColumnType::Decimal,
        "real" => ColumnType::Real,
        "double precision" => ColumnType::Double,
        "user-defined" => ColumnType::Text,
        _ => ColumnType::Unsupported(data_type.to_string()),
    }
}

pub fn diff(current: &[Table], desired: &[Table], dialect: &str) -> Vec<String> {
    let current_map: BTreeMap<&str, &Table> = current
        .iter()
        .map(|table| (table.name.as_str(), table))
        .collect();
    let mut statements = Vec::new();
    for table in desired {
        match current_map.get(table.name.as_str()) {
            None => {
                statements.extend(split_sql(&table.render_create(dialect)));
            }
            Some(existing) => {
                let columns: HashSet<&str> = existing
                    .columns
                    .iter()
                    .map(|column| column.name.as_str())
                    .collect();
                for column in &table.columns {
                    if !columns.contains(column.name.as_str()) {
                        statements.push(table.render_add_column(column, dialect));
                    }
                }
                let indexes: HashSet<&str> = existing
                    .indexes
                    .iter()
                    .map(|index| index.name.as_str())
                    .collect();
                for index in &table.indexes {
                    if !indexes.contains(index.name.as_str()) {
                        statements.push(render_index(table, index));
                    }
                }
            }
        }
    }
    statements
}

fn render_index(table: &Table, index: &Index) -> String {
    let columns = index
        .columns
        .iter()
        .map(|column| quote(column))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "CREATE {}INDEX IF NOT EXISTS {} ON {} ({})",
        if index.unique { "UNIQUE " } else { "" },
        quote(&index.name),
        quote(&table.name),
        columns
    )
}

pub fn split_sql(sql: &str) -> Vec<String> {
    let mut statements = Vec::new();
    let mut current = String::new();
    let mut chars = sql.chars().peekable();
    let mut quote_char: Option<char> = None;
    while let Some(ch) = chars.next() {
        match quote_char {
            Some(quote) => {
                current.push(ch);
                if ch == quote {
                    if chars.peek() == Some(&quote) {
                        current.push(chars.next().unwrap());
                    } else {
                        quote_char = None;
                    }
                }
            }
            None => {
                if ch == '\'' || ch == '"' {
                    quote_char = Some(ch);
                    current.push(ch);
                } else if ch == ';' {
                    if !current.trim().is_empty() {
                        statements.push(current.trim().to_string());
                    }
                    current.clear();
                } else {
                    current.push(ch);
                }
            }
        }
    }
    if !current.trim().is_empty() {
        statements.push(current.trim().to_string());
    }
    statements
}

pub async fn ensure_history(client: &Client) -> Result<(), String> {
    client
        .execute(
            "CREATE TABLE IF NOT EXISTS \"_rusma_migrations\" (\
             \"id\" TEXT PRIMARY KEY, \"checksum\" TEXT NOT NULL, \"applied_at\" TEXT NOT NULL)",
        )
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub async fn applied_migrations(client: &Client) -> Result<Vec<String>, String> {
    ensure_history(client).await?;
    let rows: Vec<(String,)> = client
        .query_raw("SELECT \"id\" FROM \"_rusma_migrations\" ORDER BY \"id\"")
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

pub async fn apply_statements(client: &Client, statements: &[String]) -> Result<(), String> {
    if statements.is_empty() {
        return Ok(());
    }
    for statement in statements {
        client
            .execute(statement)
            .await
            .map_err(|error| format!("failed to apply `{}`: {error}", short(statement)))?;
    }
    Ok(())
}

pub async fn apply_migration(client: &Client, id: &str, sql: &str) -> Result<(), String> {
    ensure_history(client).await?;
    let transaction = client.begin().await.map_err(|error| error.to_string())?;
    for statement in split_sql(sql) {
        transaction
            .execute(&statement)
            .await
            .map_err(|error| format!("failed to apply `{}`: {error}", short(&statement)))?;
    }
    let checksum = checksum(sql);
    let applied_at = chrono::Utc::now().to_rfc3339();
    transaction
        .query_raw(
            "INSERT INTO \"_rusma_migrations\" (\"id\", \"checksum\", \"applied_at\") VALUES (?, ?, ?)",
        )
        .bind(id)
        .bind(checksum)
        .bind(applied_at)
        .execute()
        .await
        .map_err(|error| error.to_string())?;
    transaction
        .commit()
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

pub fn migration_dirs(root: &Path) -> Vec<(String, std::path::PathBuf)> {
    let directory = root.join("prisma/migrations");
    let Ok(entries) = fs::read_dir(&directory) else {
        return Vec::new();
    };
    let mut migrations = Vec::new();
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if entry.path().join("migration.sql").exists() {
            migrations.push((name, entry.path()));
        }
    }
    migrations.sort();
    migrations
}

pub fn write_migration(root: &Path, name: &str, statements: &[String]) -> Result<String, String> {
    let timestamp = chrono::Utc::now().format("%Y%m%d%H%M%S");
    let id = format!("{timestamp}_{name}");
    let directory = root.join("prisma/migrations").join(&id);
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let sql = statements
        .iter()
        .map(|statement| format!("{};", statement.trim_end_matches(';')))
        .collect::<Vec<_>>()
        .join("\n\n");
    fs::write(directory.join("migration.sql"), format!("{sql}\n"))
        .map_err(|error| error.to_string())?;
    Ok(id)
}

pub fn checksum(sql: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in sql.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn short(sql: &str) -> String {
    let single = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.len() > 80 {
        format!("{}...", &single[..77])
    } else {
        single
    }
}
