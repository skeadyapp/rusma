//! Schema diffing, introspection and migration application.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use rusma::{Client, Dialect};
use rusma_schema::ddl::{
    Column, ColumnType, EnumType, ForeignKey, Index, IndexColumn, Table, quote,
};
use rusma_schema::{Expr, Field, Model, Provider, Schema};

pub fn tables_from_schema(schema: &Schema, provider: Provider) -> Result<Vec<Table>, String> {
    let mut tables = Vec::new();
    for model in schema.models() {
        tables.push(table_from_model(model, schema, provider)?);
    }
    Ok(tables)
}

/// Read one `@@index` entry. Prisma allows `field(sort: Desc)` and
/// `field(ops: raw(...))`; the sort direction reaches the DDL, the operator
/// class is not modelled yet.
fn index_column(model: &Model, item: &Expr) -> Option<IndexColumn> {
    let (name, args) = match item {
        Expr::Ident(name) => (name.as_str(), &[][..]),
        Expr::Func(name, args) => (name.as_str(), args.as_slice()),
        _ => return None,
    };
    let field = model.field(name)?;
    let descending = args.iter().any(|arg| {
        matches!(
            arg,
            Expr::Named(key, value)
                if key == "sort"
                    && matches!(&**value, Expr::Ident(direction) if direction.eq_ignore_ascii_case("Desc"))
        )
    });
    Some(IndexColumn {
        name: field.db_name().to_string(),
        descending,
    })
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
            default: column_default(field, schema),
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
        // Prisma defaults: optional relations set NULL on delete, required
        // ones restrict, and updates cascade. Leaving them unset would fall
        // back to the database's NO ACTION and change behavior.
        let on_delete = attribute
            .arg_value("onDelete")
            .and_then(|value| match value {
                Expr::Ident(value) => Some(value.clone()),
                _ => None,
            })
            .or_else(|| {
                Some(if field.is_optional() {
                    "SetNull".to_string()
                } else {
                    "Restrict".to_string()
                })
            });
        let on_update = attribute
            .arg_value("onUpdate")
            .and_then(|value| match value {
                Expr::Ident(value) => Some(value.clone()),
                _ => None,
            })
            .or_else(|| Some("Cascade".to_string()));
        foreign_keys.push(ForeignKey {
            columns,
            ref_table: target.db_name().to_string(),
            ref_columns,
            on_delete,
            on_update,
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
        let columns: Vec<IndexColumn> = items
            .iter()
            .filter_map(|item| index_column(model, item))
            .collect();
        if columns.is_empty() {
            continue;
        }
        let column_names = columns
            .iter()
            .map(|column| column.name.as_str())
            .collect::<Vec<_>>();
        let mut name = attribute
            .arg_value("map")
            .and_then(|value| match value {
                Expr::String(value) => Some(value.clone()),
                _ => None,
            })
            .unwrap_or_else(|| format!("{}_{}_idx", model.db_name(), column_names.join("_")));
        if provider == Provider::Postgresql && name.len() > 63 {
            // PostgreSQL identifiers are limited to 63 bytes. Keep a readable
            // prefix and a stable hash so the name stays unique.
            let hash = checksum(&name);
            name = truncate_bytes(name, 54);
            name.push('_');
            name.push_str(&hash[..8]);
        }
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
    if let Some(en) = schema.enum_def(&field.ty.base) {
        if provider == Provider::Postgresql {
            return ColumnType::Enum(rusma_schema::ddl::EnumType {
                name: en.db_name().to_string(),
                values: en
                    .variants
                    .iter()
                    .map(|variant| variant.db_name().to_string())
                    .collect(),
            });
        }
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
            // Rusma binds JSON values as JSONB, so `@db.Json` is stored as
            // JSONB too. Mixing the two would fail on insert.
            "Json" | "JsonB" => ColumnType::Jsonb,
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

fn column_default(field: &Field, schema: &Schema) -> Option<String> {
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
        Expr::Ident(value) => {
            // `@default(USER)` names a Prisma variant; the column stores the
            // `@map` label when the variant has one.
            let label = schema
                .enum_def(&field.ty.base)
                .and_then(|en| en.variants.iter().find(|variant| variant.name == *value))
                .map(|variant| variant.db_name())
                .unwrap_or(value);
            Some(format!("'{}'", label.replace('\'', "''")))
        }
        _ => None,
    }
}

pub async fn introspect(client: &Client, provider: Provider) -> Result<Vec<Table>, String> {
    match provider {
        Provider::Sqlite => introspect_sqlite(client).await,
        Provider::Postgresql => introspect_postgres(client).await,
        _ => Err("unsupported database provider".into()),
    }
}

async fn introspect_sqlite(client: &Client) -> Result<Vec<Table>, String> {
    // Indexes live in their own `sqlite_master` rows, and `parse_sql` attaches
    // them to the tables by name, so read tables and indexes in one pass.
    let rows: Vec<(String, Option<String>)> = client
        .query_raw(
            "SELECT name, sql FROM sqlite_master \
             WHERE type IN ('table', 'index') AND name NOT LIKE 'sqlite_%' \
             AND name NOT LIKE '\\_rusma\\_%' ESCAPE '\\' \
             ORDER BY CASE type WHEN 'table' THEN 0 ELSE 1 END, name",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    let mut ddl = String::new();
    for (_, sql) in rows {
        let Some(sql) = sql else {
            continue;
        };
        ddl.push_str(&sql);
        ddl.push_str(";\n");
    }
    rusma_schema::import::parse_sql(&ddl)
}

type ForeignRow = (String, String, String, String, String, String, String);

async fn introspect_postgres(client: &Client) -> Result<Vec<Table>, String> {
    let columns: Vec<(String, String, String, String, String, Option<String>)> = client
        .query_raw(
            "SELECT table_name, column_name, data_type, udt_name, is_nullable, column_default \
             FROM information_schema.columns \
             WHERE table_schema = 'public' \
               AND table_name NOT IN ('_rusma_migrations', '_prisma_migrations') \
             ORDER BY table_name, ordinal_position",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;

    let mut enums: BTreeMap<String, EnumType> = BTreeMap::new();
    let enum_rows: Vec<(String, String)> = client
        .query_raw(
            "SELECT t.typname, e.enumlabel \
             FROM pg_type t \
             JOIN pg_enum e ON e.enumtypid = t.oid \
             JOIN pg_namespace n ON n.oid = t.typnamespace \
             WHERE n.nspname = 'public' \
             ORDER BY t.typname, e.enumsortorder",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    for (name, label) in enum_rows {
        enums
            .entry(name.clone())
            .or_insert_with(|| EnumType {
                name,
                values: Vec::new(),
            })
            .values
            .push(label);
    }

    let mut tables: BTreeMap<String, Table> = BTreeMap::new();
    for (table_name, column_name, data_type, udt_name, is_nullable, default) in columns {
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
        let ty = if data_type == "ARRAY" {
            let element = udt_name.strip_prefix('_').unwrap_or(&udt_name);
            if enums.contains_key(element) {
                return Err(format!(
                    "PostgreSQL array column `{table_name}.{column_name}` uses enum type `{element}`; enum lists are not supported"
                ));
            }
            let inner = postgres_array_type(&udt_name);
            match inner {
                ColumnType::Unsupported(name) => {
                    return Err(format!(
                        "PostgreSQL array column `{table_name}.{column_name}` uses unsupported element type `{name}`"
                    ));
                }
                inner => ColumnType::Array(Box::new(inner)),
            }
        } else if data_type.eq_ignore_ascii_case("user-defined") {
            match enums.get(&udt_name) {
                Some(enum_type) => ColumnType::Enum(enum_type.clone()),
                None => {
                    return Err(format!(
                        "PostgreSQL column `{table_name}.{column_name}` uses user-defined type `{udt_name}`, which Rusma does not support"
                    ));
                }
            }
        } else {
            let ty = postgres_type(&data_type);
            match ty {
                ColumnType::Unsupported(name) => {
                    return Err(format!(
                        "PostgreSQL column `{table_name}.{column_name}` uses unsupported type `{name}`"
                    ));
                }
                ty => ty,
            }
        };
        entry.columns.push(Column {
            name: column_name,
            ty,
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

    // Match each referencing column with the referenced column at the same
    // ordinal. Joining information_schema views by constraint name alone
    // multiplies composite keys into an N x N product.
    let foreign: Vec<ForeignRow> = client
        .query_raw(
            "SELECT t.relname, c.conname, a.attname, rt.relname, ra.attname, \
                    c.confdeltype::text, c.confupdtype::text \
             FROM pg_constraint c \
             JOIN pg_class t ON t.oid = c.conrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             JOIN pg_class rt ON rt.oid = c.confrelid \
             JOIN LATERAL unnest(c.conkey) WITH ORDINALITY AS k(attnum, ord) ON true \
             JOIN pg_attribute a ON a.attrelid = c.conrelid AND a.attnum = k.attnum \
             JOIN LATERAL unnest(c.confkey) WITH ORDINALITY AS rk(attnum, ord) ON rk.ord = k.ord \
             JOIN pg_attribute ra ON ra.attrelid = c.confrelid AND ra.attnum = rk.attnum \
             WHERE c.contype = 'f' AND n.nspname = 'public' \
             ORDER BY t.relname, c.conname, k.ord",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    let mut foreign_map: BTreeMap<(String, String), ForeignKey> = BTreeMap::new();
    for (table, constraint, column, ref_table, ref_column, delete_rule, update_rule) in foreign {
        let entry = foreign_map
            .entry((table, constraint))
            .or_insert_with(|| ForeignKey {
                columns: Vec::new(),
                ref_table,
                ref_columns: Vec::new(),
                on_delete: pg_action(&delete_rule),
                on_update: pg_action(&update_rule),
            });
        entry.columns.push(column);
        entry.ref_columns.push(ref_column);
    }
    for ((table, _), foreign_key) in foreign_map {
        if let Some(table) = tables.get_mut(&table) {
            table.foreign_keys.push(foreign_key);
        }
    }

    let index_rows: Vec<IndexRow> = client
        .query_raw(
            "SELECT t.relname, i.relname, a.attname, ix.indisunique, \
                    (o.option & 1) = 1, k.ord \
             FROM pg_index ix \
             JOIN pg_class t ON t.oid = ix.indrelid \
             JOIN pg_class i ON i.oid = ix.indexrelid \
             JOIN pg_namespace n ON n.oid = t.relnamespace \
             JOIN LATERAL unnest(ix.indkey::smallint[]) WITH ORDINALITY AS k(attnum, ord) ON true \
             JOIN LATERAL unnest(ix.indoption::smallint[]) WITH ORDINALITY AS o(option, ord) \
               ON o.ord = k.ord \
             JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = k.attnum \
             WHERE n.nspname = 'public' AND t.relkind = 'r' AND NOT ix.indisprimary \
               AND ix.indpred IS NULL AND ix.indexprs IS NULL AND ix.indisvalid \
               AND NOT ix.indisexclusion AND ix.indnkeyatts = ix.indnatts \
               AND NOT (0 = ANY(ix.indkey::smallint[])) \
             ORDER BY t.relname, i.relname, k.ord",
        )
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    attach_indexes(&mut tables, index_rows);

    Ok(tables.into_values().collect())
}

/// One column of one PostgreSQL index, as returned by the catalog query.
type IndexRow = (String, String, String, bool, bool, i64);

type IndexGroup = BTreeMap<(String, String), (bool, Vec<(i64, IndexColumn)>)>;

/// Attach catalog indexes to their tables. Indexes that merely back a primary
/// key or unique constraint are skipped: those are already expressed as `@id`
/// or `@unique` in the schema.
fn attach_indexes(tables: &mut BTreeMap<String, Table>, rows: Vec<IndexRow>) {
    let mut grouped: IndexGroup = BTreeMap::new();
    for (table, index, column, unique, descending, ord) in rows {
        let entry = grouped
            .entry((table, index))
            .or_insert((unique, Vec::new()));
        entry.0 |= unique;
        entry.1.push((
            ord,
            IndexColumn {
                name: column,
                descending,
            },
        ));
    }
    for ((table_name, index_name), (unique, mut columns)) in grouped {
        columns.sort_by_key(|(ord, _)| *ord);
        let Some(table) = tables.get_mut(&table_name) else {
            continue;
        };
        let names: Vec<&str> = columns
            .iter()
            .map(|(_, column)| column.name.as_str())
            .collect();
        let backs_key = unique
            && (same_columns(&names, &table.primary_key)
                || table
                    .unique
                    .iter()
                    .any(|unique| same_columns(&names, unique)));
        if backs_key || table.indexes.iter().any(|index| index.name == index_name) {
            continue;
        }
        table.indexes.push(Index {
            name: index_name,
            columns: columns.into_iter().map(|(_, column)| column).collect(),
            unique,
        });
    }
}

fn same_columns(left: &[&str], right: &[String]) -> bool {
    left.len() == right.len() && left.iter().zip(right).all(|(left, right)| *left == right)
}

/// `udt_name` of a PostgreSQL array column carries a leading underscore
/// (`_text`, `_int4`).
fn postgres_array_type(udt_name: &str) -> ColumnType {
    match udt_name.strip_prefix('_').unwrap_or(udt_name) {
        "text" | "varchar" | "bpchar" | "name" | "citext" => ColumnType::Text,
        "int2" | "int4" => ColumnType::Integer,
        "int8" => ColumnType::BigInt,
        "float4" => ColumnType::Real,
        "float8" => ColumnType::Double,
        "bool" => ColumnType::Boolean,
        "timestamptz" | "timestamp" => ColumnType::DateTime,
        "date" => ColumnType::Date,
        "time" | "timetz" => ColumnType::Time,
        "json" => ColumnType::Json,
        "jsonb" => ColumnType::Jsonb,
        "bytea" => ColumnType::Bytes,
        "uuid" => ColumnType::Uuid,
        "numeric" => ColumnType::Decimal,
        other => ColumnType::Unsupported(other.to_string()),
    }
}

/// PostgreSQL stores referential actions as single characters in `pg_constraint`.
fn pg_action(code: &str) -> Option<String> {
    let action = match code {
        "a" => "NoAction",
        "r" => "Restrict",
        "c" => "Cascade",
        "n" => "SetNull",
        "d" => "SetDefault",
        _ => return None,
    };
    Some(action.to_string())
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

pub struct Diff {
    pub statements: Vec<String>,
    pub warnings: Vec<String>,
}

fn same_action(left: Option<&str>, right: Option<&str>) -> bool {
    left.unwrap_or("").eq_ignore_ascii_case(right.unwrap_or(""))
}

/// Compare column types, treating an enum as its storage type so a label change
/// is reported once by the enum warning instead of again as a type change.
fn type_changed(old: &ColumnType, new: &ColumnType) -> bool {
    match (old, new) {
        (ColumnType::Enum(left), ColumnType::Enum(right)) => left.name != right.name,
        (ColumnType::Enum(_), ColumnType::Text) | (ColumnType::Text, ColumnType::Enum(_)) => false,
        _ => old != new,
    }
}

fn same_foreign_key_columns(left: &ForeignKey, right: &ForeignKey) -> bool {
    left.columns == right.columns
        && left.ref_table == right.ref_table
        && left.ref_columns == right.ref_columns
}

fn same_foreign_key(left: &ForeignKey, right: &ForeignKey) -> bool {
    same_foreign_key_columns(left, right)
        && same_action(left.on_delete.as_deref(), right.on_delete.as_deref())
        && same_action(left.on_update.as_deref(), right.on_update.as_deref())
}

pub fn diff(current: &[Table], desired: &[Table], dialect: &str) -> Diff {
    let current_map: BTreeMap<&str, &Table> = current
        .iter()
        .map(|table| (table.name.as_str(), table))
        .collect();
    let desired_names: HashSet<&str> = desired.iter().map(|table| table.name.as_str()).collect();
    let mut statements = Vec::new();
    let mut warnings = Vec::new();
    // PostgreSQL needs every enum type before the first table that uses it.
    for enum_type in rusma_schema::ddl::enum_types(desired) {
        match current
            .iter()
            .flat_map(|table| table.columns.iter())
            .find_map(|column| match &column.ty {
                ColumnType::Enum(existing) if existing.name == enum_type.name => Some(existing),
                _ => None,
            }) {
            None => {
                if let Some(create) = enum_type.render_create(dialect) {
                    statements.push(create);
                }
            }
            Some(existing) => {
                if existing.values != enum_type.values {
                    warnings.push(format!(
                        "enum `{}` value change is not applied; add or remove the labels with SQL",
                        enum_type.name
                    ));
                }
            }
        }
    }
    for table in current {
        if !desired_names.contains(table.name.as_str()) {
            warnings.push(format!(
                "table `{}` is no longer in the schema; dropping it is not applied",
                table.name
            ));
        }
    }
    for table in desired {
        match current_map.get(table.name.as_str()) {
            None => {
                statements.extend(split_sql(&table.render_create(dialect)));
            }
            Some(existing) => {
                for column in &table.columns {
                    match existing.column(&column.name) {
                        None => {
                            if column.auto_increment && dialect == "sqlite" {
                                warnings.push(format!(
                                    "SQLite cannot add the AUTOINCREMENT column `{}.{}`; the table has to be recreated",
                                    table.name, column.name
                                ));
                                // Emitting `INTEGER NOT NULL` would add a
                                // column without a default or a key, so leave
                                // the table untouched until it is recreated.
                                continue;
                            }
                            if !column.nullable
                                && column.default.is_none()
                                && !column.auto_increment
                            {
                                warnings.push(format!(
                                    "adding required column `{}.{}` without a default will fail on a non-empty table",
                                    table.name, column.name
                                ));
                            }
                            statements.push(table.render_add_column(column, dialect));
                        }
                        Some(old) => {
                            if type_changed(&old.ty, &column.ty) {
                                warnings.push(format!(
                                    "type change on `{}.{}` is not applied",
                                    table.name, column.name
                                ));
                            }
                            if old.nullable != column.nullable {
                                warnings.push(format!(
                                    "nullability change on `{}.{}` is not applied",
                                    table.name, column.name
                                ));
                            }
                            if old.default.is_some() != column.default.is_some() {
                                warnings.push(format!(
                                    "default change on `{}.{}` is not applied",
                                    table.name, column.name
                                ));
                            }
                        }
                    }
                }
                for old in &existing.columns {
                    if table.column(&old.name).is_none() {
                        warnings.push(format!(
                            "column `{}.{}` is no longer in the schema; dropping it is not applied",
                            table.name, old.name
                        ));
                    }
                }
                if existing.primary_key != table.primary_key {
                    warnings.push(format!(
                        "primary key change on `{}` is not applied",
                        table.name
                    ));
                }
                for unique in &table.unique {
                    if !existing.unique.contains(unique) {
                        warnings.push(format!(
                            "unique constraint on `{}` ({}) is not applied",
                            table.name,
                            unique.join(", ")
                        ));
                    }
                }
                for unique in &existing.unique {
                    if !table.unique.contains(unique) {
                        warnings.push(format!(
                            "unique constraint on `{}` ({}) is no longer in the schema; dropping it is not applied",
                            table.name,
                            unique.join(", ")
                        ));
                    }
                }
                for foreign_key in &table.foreign_keys {
                    let present = existing
                        .foreign_keys
                        .iter()
                        .any(|old| same_foreign_key(old, foreign_key));
                    if !present {
                        let same_columns = existing
                            .foreign_keys
                            .iter()
                            .any(|old| same_foreign_key_columns(old, foreign_key));
                        if same_columns {
                            warnings.push(format!(
                                "referential action change on foreign key `{}` ({}) is not applied",
                                table.name,
                                foreign_key.columns.join(", ")
                            ));
                        } else {
                            warnings.push(format!(
                                "foreign key on `{}` ({}) is not applied",
                                table.name,
                                foreign_key.columns.join(", ")
                            ));
                        }
                    }
                }
                for old in &existing.foreign_keys {
                    if !table
                        .foreign_keys
                        .iter()
                        .any(|foreign_key| same_foreign_key_columns(old, foreign_key))
                    {
                        warnings.push(format!(
                            "foreign key on `{}` ({}) is no longer in the schema; dropping it is not applied",
                            table.name,
                            old.columns.join(", ")
                        ));
                    }
                }
                let existing_indexes: BTreeMap<&str, &Index> = existing
                    .indexes
                    .iter()
                    .map(|index| (index.name.as_str(), index))
                    .collect();
                for index in &table.indexes {
                    match existing_indexes.get(index.name.as_str()) {
                        None => statements.push(render_index(table, index)),
                        Some(old) => {
                            if old.columns != index.columns || old.unique != index.unique {
                                warnings.push(format!(
                                    "index definition change on `{}.{}` is not applied",
                                    table.name, index.name
                                ));
                            }
                        }
                    }
                }
                for old in &existing.indexes {
                    if !table.indexes.iter().any(|index| index.name == old.name) {
                        warnings.push(format!(
                            "index `{}.{}` is no longer in the schema; dropping it is not applied",
                            table.name, old.name
                        ));
                    }
                }
            }
        }
    }
    Diff {
        statements,
        warnings,
    }
}

fn render_index(table: &Table, index: &Index) -> String {
    let columns = index
        .columns
        .iter()
        .map(|column| {
            if column.descending {
                format!("{} DESC", quote(&column.name))
            } else {
                quote(&column.name)
            }
        })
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

async fn history_exists(client: &Client) -> Result<bool, String> {
    let query = match client.dialect() {
        Dialect::Postgres => {
            "SELECT COUNT(*) FROM information_schema.tables \
             WHERE table_schema = 'public' AND table_name = '_rusma_migrations'"
        }
        Dialect::Sqlite => {
            "SELECT COUNT(*) FROM sqlite_master \
             WHERE type = 'table' AND name = '_rusma_migrations'"
        }
        _ => return Err("unsupported database dialect".into()),
    };
    let (count,): (i64,) = client
        .query_raw(query)
        .fetch_one()
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "migration history check returned no row".to_string())?;
    Ok(count > 0)
}

pub async fn applied_migrations(client: &Client) -> Result<Vec<String>, String> {
    if !history_exists(client).await? {
        return Ok(Vec::new());
    }
    let rows: Vec<(String,)> = client
        .query_raw("SELECT \"id\" FROM \"_rusma_migrations\" ORDER BY \"id\"")
        .fetch_all()
        .await
        .map_err(|error| error.to_string())?;
    Ok(rows.into_iter().map(|(id,)| id).collect())
}

pub async fn migration_history(client: &Client) -> Result<Vec<(String, String)>, String> {
    ensure_history(client).await?;
    client
        .query_raw("SELECT \"id\", \"checksum\" FROM \"_rusma_migrations\" ORDER BY \"id\"")
        .fetch_all()
        .await
        .map_err(|error| error.to_string())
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
    let placeholders = match client.dialect() {
        Dialect::Postgres => "$1, $2, $3",
        Dialect::Sqlite => "?, ?, ?",
        _ => return Err("unsupported database dialect".into()),
    };
    transaction
        .query_raw(&format!(
            "INSERT INTO \"_rusma_migrations\" (\"id\", \"checksum\", \"applied_at\") VALUES ({placeholders})"
        ))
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

pub fn write_migration(
    root: &Path,
    name: &str,
    statements: &[String],
) -> Result<(String, String), String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "invalid migration name `{name}`; use letters, digits, `_` or `-`"
        ));
    }
    let timestamp = chrono::Utc::now().format("%Y%m%d%H%M%S").to_string();
    write_migration_at(root, name, &timestamp, statements)
}

fn write_migration_at(
    root: &Path,
    name: &str,
    timestamp: &str,
    statements: &[String],
) -> Result<(String, String), String> {
    let migrations = root.join("prisma/migrations");
    fs::create_dir_all(&migrations).map_err(|error| error.to_string())?;
    let id = format!("{timestamp}_{name}");
    let directory = migrations.join(&id);
    match fs::create_dir(&directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            return Err(format!("migration `{id}` already exists"));
        }
        Err(error) => return Err(error.to_string()),
    }
    let sql = statements
        .iter()
        .map(|statement| format!("{};", statement.trim_end_matches(';')))
        .collect::<Vec<_>>()
        .join("\n\n");
    let contents = format!("{sql}\n");
    if let Err(error) = fs::write(directory.join("migration.sql"), &contents) {
        let _ = fs::remove_dir_all(&directory);
        return Err(error.to_string());
    }
    Ok((id, contents))
}

fn truncate_bytes(mut value: String, max: usize) -> String {
    while value.len() > max {
        value.pop();
    }
    value
}

/// Remove a migration directory that was written but never applied.
pub fn remove_migration(root: &Path, id: &str) -> Result<(), String> {
    fs::remove_dir_all(root.join("prisma/migrations").join(id)).map_err(|error| error.to_string())
}

pub fn checksum(sql: &str) -> String {
    // Trailing whitespace differs between an in-memory statement list and the
    // file it was written to. Both sides hash the same trimmed text.
    let digest = rusma::id::sha256(sql.trim_end().as_bytes());
    let mut out = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// The pre-1.0 checksum format, kept so existing `_rusma_migrations` rows can
/// be verified and upgraded instead of being reported as modified.
pub fn legacy_checksum(sql: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in sql.trim_end().bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn legacy_checksum_matches(stored: &str, sql: &str) -> bool {
    stored.len() == 16
        && stored.bytes().all(|byte| byte.is_ascii_hexdigit())
        && stored.eq_ignore_ascii_case(&legacy_checksum(sql))
}

pub async fn update_checksum(client: &Client, id: &str, checksum: &str) -> Result<(), String> {
    let statement = match client.dialect() {
        Dialect::Postgres => "UPDATE \"_rusma_migrations\" SET \"checksum\" = $1 WHERE \"id\" = $2",
        Dialect::Sqlite => "UPDATE \"_rusma_migrations\" SET \"checksum\" = ? WHERE \"id\" = ?",
        _ => return Err("unsupported database dialect".into()),
    };
    client
        .query_raw(statement)
        .bind(checksum)
        .bind(id)
        .execute()
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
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

    #[test]
    fn write_migration_refuses_to_reuse_an_existing_timestamp() {
        let root = std::env::temp_dir().join(format!(
            "rusma-migration-collision-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&root).unwrap();
        let first = write_migration_at(
            &root,
            "init",
            "20260101000000",
            &["CREATE TABLE t (id INTEGER PRIMARY KEY)".to_string()],
        )
        .unwrap();
        let path = root
            .join("prisma/migrations")
            .join(&first.0)
            .join("migration.sql");
        let before = fs::read_to_string(&path).unwrap();

        let second = write_migration_at(
            &root,
            "init",
            "20260101000000",
            &["DROP TABLE t".to_string()],
        );
        assert!(second.is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), before);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn postgres_array_types_follow_the_udt_name() {
        assert_eq!(postgres_array_type("_text"), ColumnType::Text);
        assert_eq!(postgres_array_type("_int4"), ColumnType::Integer);
        assert_eq!(postgres_array_type("_int8"), ColumnType::BigInt);
        assert_eq!(postgres_array_type("_bool"), ColumnType::Boolean);
        assert_eq!(postgres_array_type("_uuid"), ColumnType::Uuid);
        assert_eq!(postgres_array_type("_jsonb"), ColumnType::Jsonb);
        assert_eq!(
            postgres_array_type("_custom"),
            ColumnType::Unsupported("custom".to_string())
        );
    }

    #[tokio::test]
    async fn postgres_introspection_runs_against_the_live_catalog() {
        let Ok(url) = std::env::var("RUSMA_TEST_PG_URL") else {
            return;
        };
        let client = Client::connect(&url).await.expect("connect");
        for statement in [
            "DROP TABLE IF EXISTS \"IntrospectChild\"",
            "DROP TABLE IF EXISTS \"IntrospectSelf\"",
            "DROP TABLE IF EXISTS \"IntrospectParent\"",
            "CREATE TABLE \"IntrospectParent\" (\"a\" INTEGER NOT NULL, \"b\" INTEGER NOT NULL, PRIMARY KEY (\"a\", \"b\"))",
            "CREATE TABLE \"IntrospectChild\" (\"id\" INTEGER PRIMARY KEY, \"pa\" INTEGER NOT NULL, \"pb\" INTEGER NOT NULL, FOREIGN KEY (\"pa\", \"pb\") REFERENCES \"IntrospectParent\"(\"a\", \"b\") ON DELETE CASCADE)",
            "CREATE TABLE \"IntrospectSelf\" (\"x\" INTEGER NOT NULL, \"y\" INTEGER NOT NULL, \"px\" INTEGER, \"py\" INTEGER, PRIMARY KEY (\"x\", \"y\"), FOREIGN KEY (\"px\", \"py\") REFERENCES \"IntrospectSelf\"(\"x\", \"y\"))",
            "CREATE UNIQUE INDEX \"IntrospectChild_partial\" ON \"IntrospectChild\" (\"pa\") WHERE \"pb\" > 0",
            "CREATE INDEX \"IntrospectChild_lower\" ON \"IntrospectChild\" (lower(\"pa\"::text))",
            "CREATE INDEX \"IntrospectChild_pa_pb_idx\" ON \"IntrospectChild\" (\"pa\", \"pb\" DESC)",
        ] {
            client.execute(statement).await.expect(statement);
        }
        let tables = introspect(&client, Provider::Postgresql)
            .await
            .expect("introspect");
        // When the e2e fixture is present, its declared index must come back.
        if let Some(post) = tables.iter().find(|table| table.name == "Post") {
            assert!(
                post.indexes
                    .iter()
                    .any(|index| index.name == "Post_authorId_idx"),
                "{:?}",
                post.indexes
            );
            assert!(
                post.foreign_keys.iter().any(|key| key.ref_table == "User"),
                "{:?}",
                post.foreign_keys
            );
            let schema = rusma_schema::import::to_prisma_schema(&tables, "postgresql");
            assert!(schema.contains("@relation"), "{schema}");
        }

        // Composite foreign keys keep their column order instead of expanding
        // into an N x N product.
        let child = tables
            .iter()
            .find(|table| table.name == "IntrospectChild")
            .expect("child table");
        let foreign = child
            .foreign_keys
            .iter()
            .find(|key| key.ref_table == "IntrospectParent")
            .expect("composite foreign key");
        assert_eq!(foreign.columns, vec!["pa", "pb"]);
        assert_eq!(foreign.ref_columns, vec!["a", "b"]);
        assert_eq!(foreign.on_delete.as_deref(), Some("Cascade"));

        let self_ref = tables
            .iter()
            .find(|table| table.name == "IntrospectSelf")
            .expect("self table");
        let foreign = self_ref
            .foreign_keys
            .iter()
            .find(|key| key.ref_table == "IntrospectSelf")
            .expect("self-referencing composite foreign key");
        assert_eq!(foreign.columns, vec!["px", "py"]);
        assert_eq!(foreign.ref_columns, vec!["x", "y"]);

        // Partial and expression indexes cannot be represented in Prisma.
        let names = child
            .indexes
            .iter()
            .map(|index| index.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["IntrospectChild_pa_pb_idx"], "{names:?}");
        let index = &child.indexes[0];
        assert!(!index.unique);
        assert_eq!(
            index
                .columns
                .iter()
                .map(|column| (column.name.as_str(), column.descending))
                .collect::<Vec<_>>(),
            vec![("pa", false), ("pb", true)]
        );

        for statement in [
            "DROP TABLE IF EXISTS \"IntrospectChild\"",
            "DROP TABLE IF EXISTS \"IntrospectSelf\"",
            "DROP TABLE IF EXISTS \"IntrospectParent\"",
        ] {
            client.execute(statement).await.expect(statement);
        }

        ensure_history(&client).await.expect("history");
        let tables = introspect(&client, Provider::Postgresql)
            .await
            .expect("introspect excludes migration history");
        assert!(
            tables.iter().all(|table| table.name != "_rusma_migrations"),
            "{tables:?}"
        );

        for statement in [
            "DROP TABLE IF EXISTS \"NativeEnumProbe\"",
            "DROP TYPE IF EXISTS \"MoodProbe\"",
            "CREATE TYPE \"MoodProbe\" AS ENUM ('happy', 'sad')",
            "CREATE TABLE \"NativeEnumProbe\" (\"id\" INTEGER PRIMARY KEY, \"mood\" \"MoodProbe\" NOT NULL, \"other\" \"MoodProbe\")",
        ] {
            client.execute(statement).await.expect(statement);
        }
        let tables = introspect(&client, Provider::Postgresql)
            .await
            .expect("native enum is importable");
        let probe = tables
            .iter()
            .find(|table| table.name == "NativeEnumProbe")
            .expect("probe table");
        assert_eq!(
            probe.columns[1].ty,
            ColumnType::Enum(EnumType {
                name: "MoodProbe".into(),
                values: vec!["happy".into(), "sad".into()],
            }),
            "{:?}",
            probe.columns[1].ty
        );
        assert!(probe.columns[2].nullable);
        let only = |name: &str| {
            tables
                .iter()
                .filter(|table| table.name == name)
                .cloned()
                .collect::<Vec<_>>()
        };
        let schema = rusma_schema::import::to_prisma_schema(&only("NativeEnumProbe"), "postgresql");
        assert!(schema.contains("enum MoodProbe"), "{schema}");
        assert!(schema.contains("mood MoodProbe"), "{schema}");
        assert!(
            rusma_schema::parse_and_validate(&schema).is_ok(),
            "imported enum schema must validate:\n{schema}"
        );
        for statement in [
            "DROP TABLE IF EXISTS \"NativeEnumProbe\"",
            "DROP TYPE IF EXISTS \"MoodProbe\"",
        ] {
            client.execute(statement).await.expect(statement);
        }

        client
            .execute("DROP TABLE IF EXISTS \"DateTimeProbe\"")
            .await
            .unwrap();
        client
            .execute(
                "CREATE TABLE \"DateTimeProbe\" (\"id\" INTEGER PRIMARY KEY, \"day\" DATE, \"at\" TIME)",
            )
            .await
            .unwrap();
        let tables = introspect(&client, Provider::Postgresql)
            .await
            .expect("DATE/TIME is importable");
        let probe = tables
            .iter()
            .find(|table| table.name == "DateTimeProbe")
            .expect("probe table");
        assert_eq!(probe.columns[1].ty, ColumnType::Date);
        assert_eq!(probe.columns[2].ty, ColumnType::Time);
        let probe_table = vec![probe.clone()];
        let schema = rusma_schema::import::to_prisma_schema(&probe_table, "postgresql");
        assert!(schema.contains("@db.Date"), "{schema}");
        assert!(schema.contains("@db.Time"), "{schema}");
        assert!(
            rusma_schema::parse_and_validate(&schema).is_ok(),
            "imported date/time schema must validate:\n{schema}"
        );
        client
            .execute("DROP TABLE IF EXISTS \"DateTimeProbe\"")
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn sqlite_introspection_skips_partial_and_expression_indexes() {
        let client = Client::connect("sqlite::memory:").await.expect("connect");
        for statement in [
            "CREATE TABLE \"User\" (\"id\" INTEGER PRIMARY KEY, \"email\" TEXT, \"deletedAt\" DATETIME, \"a\" INTEGER, \"attempts\" INTEGER)",
            "CREATE UNIQUE INDEX \"User_email_active\" ON \"User\" (\"email\") WHERE \"deletedAt\" IS NULL",
            "CREATE INDEX \"User_lower_email\" ON \"User\" (lower(\"email\"))",
            "CREATE INDEX \"User_a_pos\" ON \"User\" (\"a\") WHERE \"a\" > 0",
            "CREATE UNIQUE INDEX \"User_attempts\" ON \"User\" (\"email\") WHERE \"a\" IS NOT NULL AND \"attempts\" != 0",
            "CREATE INDEX \"User_deleted_idx\" ON \"User\" (\"deletedAt\", \"email\")",
        ] {
            client.execute(statement).await.expect(statement);
        }
        let tables = introspect(&client, Provider::Sqlite)
            .await
            .expect("introspect");
        assert_eq!(tables.len(), 1);
        let names = tables[0]
            .indexes
            .iter()
            .map(|index| index.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["User_deleted_idx"], "{names:?}");
    }

    #[test]
    fn default_referential_actions_follow_prisma() {
        let source = r#"
datasource db {
  provider = "sqlite"
}

model Parent {
  id       Int      @id @default(autoincrement())
  children Child[]
  profile  Profile?
}

model Child {
  id       Int    @id @default(autoincrement())
  parentId Int
  parent   Parent @relation(fields: [parentId], references: [id])
}

model Profile {
  id       Int    @id @default(autoincrement())
  parentId Int?
  parent   Parent? @relation(fields: [parentId], references: [id])
}
"#;
        let schema = rusma_schema::parse_and_validate(source).expect("schema");
        let tables = tables_from_schema(&schema, Provider::Sqlite).expect("tables");
        let child = tables.iter().find(|table| table.name == "Child").unwrap();
        let key = &child.foreign_keys[0];
        assert_eq!(key.on_delete.as_deref(), Some("Restrict"));
        assert_eq!(key.on_update.as_deref(), Some("Cascade"));
        let profile = tables.iter().find(|table| table.name == "Profile").unwrap();
        let key = &profile.foreign_keys[0];
        assert_eq!(key.on_delete.as_deref(), Some("SetNull"));
        assert_eq!(key.on_update.as_deref(), Some("Cascade"));
        let ddl = child.render_create("sqlite");
        assert!(ddl.contains("ON DELETE RESTRICT"), "{ddl}");
        assert!(ddl.contains("ON UPDATE CASCADE"), "{ddl}");
    }

    #[test]
    fn attaches_catalog_indexes_and_skips_constraint_backups() {
        let column = |name: &str| Column {
            name: name.to_string(),
            ty: ColumnType::Text,
            nullable: true,
            default: None,
            auto_increment: false,
        };
        let mut tables = BTreeMap::new();
        tables.insert(
            "User".to_string(),
            Table {
                name: "User".to_string(),
                columns: vec![
                    column("id"),
                    column("email"),
                    column("name"),
                    column("handle"),
                ],
                primary_key: vec!["id".to_string()],
                unique: vec![vec!["email".to_string()]],
                foreign_keys: Vec::new(),
                indexes: Vec::new(),
            },
        );
        let row = |index: &str, column: &str, unique: bool, desc: bool, ord: i64| {
            (
                "User".to_string(),
                index.to_string(),
                column.to_string(),
                unique,
                desc,
                ord,
            )
        };
        let rows = vec![
            // Backs the primary key and the email unique constraint: skipped.
            row("User_pkey", "id", true, false, 1),
            row("User_email_key", "email", true, false, 1),
            // A real composite index, rows out of order so `ord` matters.
            row("User_name_id_idx", "id", false, false, 2),
            row("User_name_id_idx", "name", false, true, 1),
            // A standalone unique index on a column without a constraint.
            row("User_handle_key", "handle", true, false, 1),
        ];

        attach_indexes(&mut tables, rows);

        let indexes = &tables["User"].indexes;
        assert_eq!(indexes.len(), 2, "{indexes:?}");
        let composite = indexes
            .iter()
            .find(|index| index.name == "User_name_id_idx")
            .expect("composite index");
        assert!(!composite.unique);
        assert_eq!(
            composite
                .columns
                .iter()
                .map(|column| (column.name.as_str(), column.descending))
                .collect::<Vec<_>>(),
            vec![("name", true), ("id", false)]
        );
        let unique = indexes
            .iter()
            .find(|index| index.name == "User_handle_key")
            .expect("unique index");
        assert!(unique.unique);
    }

    #[test]
    fn rejects_migration_names_that_escape_the_directory() {
        assert!(write_migration(Path::new("."), "../evil", &[]).is_err());
        assert!(write_migration(Path::new("."), "", &[]).is_err());
    }

    #[test]
    fn diff_creates_enum_types_before_tables_and_warns_on_label_changes() {
        let role = |values: &[&str]| EnumType {
            name: "Role".into(),
            values: values.iter().map(|value| value.to_string()).collect(),
        };
        let item = |values: &[&str]| Table {
            name: "Item".to_string(),
            columns: vec![
                Column {
                    name: "id".to_string(),
                    ty: ColumnType::Integer,
                    nullable: false,
                    default: None,
                    auto_increment: false,
                },
                Column {
                    name: "role".to_string(),
                    ty: ColumnType::Enum(role(values)),
                    nullable: false,
                    default: None,
                    auto_increment: false,
                },
            ],
            primary_key: vec!["id".to_string()],
            unique: Vec::new(),
            foreign_keys: Vec::new(),
            indexes: Vec::new(),
        };

        // New type and table: the type has to exist before the column uses it.
        let postgres = diff(&[], &[item(&["USER", "ADMIN"])], "postgresql");
        assert_eq!(
            postgres.statements.first().map(String::as_str),
            Some("CREATE TYPE \"Role\" AS ENUM ('USER', 'ADMIN')"),
            "{:?}",
            postgres.statements
        );
        assert!(
            postgres
                .statements
                .iter()
                .any(|statement| statement.contains("CREATE TABLE \"Item\"")),
            "{:?}",
            postgres.statements
        );

        // SQLite has no enum type, so the table alone is created.
        let sqlite = diff(&[], &[item(&["USER", "ADMIN"])], "sqlite");
        assert_eq!(sqlite.statements.len(), 1, "{:?}", sqlite.statements);
        assert!(sqlite.statements[0].contains("\"role\" TEXT NOT NULL"));
    }

    #[test]
    fn diff_warns_when_enum_labels_change() {
        let role = |values: &[&str]| EnumType {
            name: "Role".into(),
            values: values.iter().map(|value| value.to_string()).collect(),
        };
        let item = |values: &[&str]| Table {
            name: "Item".to_string(),
            columns: vec![
                Column {
                    name: "id".to_string(),
                    ty: ColumnType::Integer,
                    nullable: false,
                    default: None,
                    auto_increment: false,
                },
                Column {
                    name: "role".to_string(),
                    ty: ColumnType::Enum(role(values)),
                    nullable: false,
                    default: None,
                    auto_increment: false,
                },
            ],
            primary_key: vec!["id".to_string()],
            unique: Vec::new(),
            foreign_keys: Vec::new(),
            indexes: Vec::new(),
        };
        let current = vec![item(&["USER"])];
        let desired = vec![item(&["USER", "ADMIN"])];
        let diff = diff(&current, &desired, "postgresql");
        assert!(
            diff.warnings
                .iter()
                .any(|warning| warning.contains("enum `Role`")),
            "{:?}",
            diff.warnings
        );
        assert!(
            diff.statements
                .iter()
                .all(|statement| !statement.contains("CREATE TYPE")),
            "{:?}",
            diff.statements
        );
    }

    #[test]
    fn diff_reports_fk_action_index_definition_and_dropped_objects() {
        let column = |name: &str| Column {
            name: name.to_string(),
            ty: ColumnType::Text,
            nullable: false,
            default: None,
            auto_increment: false,
        };
        let foreign_key = |on_delete: &str| ForeignKey {
            columns: vec!["owner".to_string()],
            ref_table: "Owner".to_string(),
            ref_columns: vec!["id".to_string()],
            on_delete: Some(on_delete.to_string()),
            on_update: Some("Cascade".to_string()),
        };
        let current = vec![
            Table {
                name: "Item".to_string(),
                columns: vec![column("id"), column("name"), column("owner")],
                primary_key: vec!["id".to_string()],
                unique: Vec::new(),
                foreign_keys: vec![foreign_key("Restrict")],
                indexes: vec![
                    Index {
                        name: "Item_name_idx".to_string(),
                        columns: vec![IndexColumn {
                            name: "name".to_string(),
                            descending: false,
                        }],
                        unique: false,
                    },
                    Index {
                        name: "Item_old_idx".to_string(),
                        columns: vec![IndexColumn {
                            name: "owner".to_string(),
                            descending: false,
                        }],
                        unique: false,
                    },
                ],
            },
            Table {
                name: "OldTable".to_string(),
                columns: vec![column("id")],
                primary_key: vec!["id".to_string()],
                unique: Vec::new(),
                foreign_keys: Vec::new(),
                indexes: Vec::new(),
            },
        ];
        let desired = vec![Table {
            name: "Item".to_string(),
            columns: vec![column("id"), column("owner")],
            primary_key: vec!["id".to_string()],
            unique: Vec::new(),
            foreign_keys: vec![foreign_key("Cascade")],
            indexes: vec![Index {
                name: "Item_name_idx".to_string(),
                columns: vec![IndexColumn {
                    name: "name".to_string(),
                    descending: true,
                }],
                unique: false,
            }],
        }];
        let diff = diff(&current, &desired, "sqlite");
        let joined = diff.warnings.join("\n");
        assert!(joined.contains("referential action change"), "{joined}");
        assert!(joined.contains("index definition change"), "{joined}");
        assert!(
            joined.contains("column `Item.name` is no longer"),
            "{joined}"
        );
        assert!(
            joined.contains("index `Item.Item_old_idx` is no longer"),
            "{joined}"
        );
        assert!(joined.contains("table `OldTable` is no longer"), "{joined}");
        assert!(diff.statements.is_empty(), "{:?}", diff.statements);
    }
}
