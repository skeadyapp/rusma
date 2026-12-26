//! Dialect-neutral table definitions used by migrations and introspection.

use std::fmt::Write;

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ColumnType {
    Text,
    Integer,
    BigInt,
    Real,
    Double,
    Boolean,
    DateTime,
    Date,
    Time,
    Json,
    Jsonb,
    Bytes,
    Uuid,
    Decimal,
    Enum(EnumType),
    Array(Box<ColumnType>),
    Unsupported(String),
}

/// A PostgreSQL enum type. SQLite stores the values as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnumType {
    pub name: String,
    pub values: Vec<String>,
}

impl EnumType {
    /// `CREATE TYPE "Name" AS ENUM ('a', 'b')`. SQLite has no enum types, so
    /// this returns `None` for it.
    pub fn render_create(&self, dialect: &str) -> Option<String> {
        if dialect == "sqlite" {
            return None;
        }
        let values = self
            .values
            .iter()
            .map(|value| format!("'{}'", value.replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(", ");
        Some(format!(
            "CREATE TYPE {} AS ENUM ({values})",
            quote(&self.name)
        ))
    }
}

impl ColumnType {
    pub fn sql(&self, dialect: &str) -> String {
        let sqlite = dialect == "sqlite";
        match self {
            Self::Text => "TEXT".into(),
            Self::Integer => "INTEGER".into(),
            Self::BigInt => {
                if sqlite {
                    "INTEGER".into()
                } else {
                    "BIGINT".into()
                }
            }
            Self::Real => "REAL".into(),
            Self::Double => {
                if sqlite {
                    "REAL".into()
                } else {
                    "DOUBLE PRECISION".into()
                }
            }
            Self::Boolean => {
                if sqlite {
                    "INTEGER".into()
                } else {
                    "BOOLEAN".into()
                }
            }
            Self::DateTime => {
                if sqlite {
                    "DATETIME".into()
                } else {
                    "TIMESTAMPTZ".into()
                }
            }
            Self::Date => "DATE".into(),
            Self::Time => "TIME".into(),
            Self::Json => {
                if sqlite {
                    "TEXT".into()
                } else {
                    "JSON".into()
                }
            }
            Self::Jsonb => {
                if sqlite {
                    "TEXT".into()
                } else {
                    "JSONB".into()
                }
            }
            Self::Bytes => {
                if sqlite {
                    "BLOB".into()
                } else {
                    "BYTEA".into()
                }
            }
            Self::Uuid => {
                if sqlite {
                    "TEXT".into()
                } else {
                    "UUID".into()
                }
            }
            Self::Decimal => {
                if sqlite {
                    "TEXT".into()
                } else {
                    "NUMERIC(65,30)".into()
                }
            }
            Self::Enum(value) => {
                if sqlite {
                    "TEXT".into()
                } else {
                    quote(&value.name)
                }
            }
            Self::Array(inner) => {
                if sqlite {
                    "TEXT".into()
                } else {
                    format!("{}[]", inner.sql(dialect))
                }
            }
            Self::Unsupported(value) => value.clone(),
        }
    }
}

/// Distinct enum types used by these tables, in first-appearance order.
pub fn enum_types(tables: &[Table]) -> Vec<EnumType> {
    let mut out: Vec<EnumType> = Vec::new();
    for table in tables {
        for column in &table.columns {
            collect_enum(&column.ty, &mut out);
        }
    }
    out
}

fn collect_enum(ty: &ColumnType, out: &mut Vec<EnumType>) {
    match ty {
        ColumnType::Enum(value) => {
            if !out.iter().any(|existing| existing.name == value.name) {
                out.push(value.clone());
            }
        }
        ColumnType::Array(inner) => collect_enum(inner, out),
        _ => {}
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub ty: ColumnType,
    pub nullable: bool,
    pub default: Option<String>,
    pub auto_increment: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignKey {
    pub columns: Vec<String>,
    pub ref_table: String,
    pub ref_columns: Vec<String>,
    pub on_delete: Option<String>,
    pub on_update: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexColumn {
    pub name: String,
    pub descending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    pub columns: Vec<IndexColumn>,
    pub unique: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    pub primary_key: Vec<String>,
    pub unique: Vec<Vec<String>>,
    pub foreign_keys: Vec<ForeignKey>,
    pub indexes: Vec<Index>,
}

impl Table {
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.name == name)
    }

    pub fn render_add_column(&self, column: &Column, dialect: &str) -> String {
        let mut out = String::new();
        out.push_str("ALTER TABLE ");
        out.push_str(&quote(&self.name));
        out.push_str(" ADD COLUMN ");
        out.push_str(&quote(&column.name));
        out.push(' ');
        if column.auto_increment {
            if dialect == "sqlite" {
                out.push_str("INTEGER");
            } else if column.ty == ColumnType::BigInt {
                out.push_str("BIGSERIAL");
            } else {
                out.push_str("SERIAL");
            }
        } else {
            out.push_str(&column.ty.sql(dialect));
        }
        if !column.nullable {
            out.push_str(" NOT NULL");
        }
        if !column.auto_increment
            && let Some(default) = &column.default
        {
            out.push_str(" DEFAULT ");
            out.push_str(default);
        }
        out
    }

    pub fn render_create(&self, dialect: &str) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "CREATE TABLE {} (", quote(&self.name));
        let single_pk = self.primary_key.len() == 1;
        for (index, column) in self.columns.iter().enumerate() {
            if index > 0 {
                out.push_str(",\n");
            }
            out.push_str("  ");
            out.push_str(&quote(&column.name));
            out.push(' ');
            let auto = column.auto_increment && single_pk && self.primary_key[0] == column.name;
            if auto {
                if dialect == "sqlite" {
                    out.push_str("INTEGER");
                } else if column.ty == ColumnType::BigInt {
                    out.push_str("BIGSERIAL");
                } else {
                    out.push_str("SERIAL");
                }
            } else {
                out.push_str(&column.ty.sql(dialect));
            }
            if auto {
                out.push_str(" PRIMARY KEY");
                if dialect == "sqlite" {
                    out.push_str(" AUTOINCREMENT");
                }
            } else if !column.nullable {
                out.push_str(" NOT NULL");
            }
            if let Some(default) = &column.default {
                out.push_str(" DEFAULT ");
                out.push_str(default);
            }
            if single_pk && self.primary_key[0] == column.name && !auto {
                out.push_str(" PRIMARY KEY");
            }
        }
        if self.primary_key.len() > 1 {
            out.push_str(",\n  PRIMARY KEY (");
            out.push_str(&quoted_list(&self.primary_key));
            out.push(')');
        }
        for unique in &self.unique {
            out.push_str(",\n  UNIQUE (");
            out.push_str(&quoted_list(unique));
            out.push(')');
        }
        for foreign_key in &self.foreign_keys {
            out.push_str(",\n  FOREIGN KEY (");
            out.push_str(&quoted_list(&foreign_key.columns));
            out.push_str(") REFERENCES ");
            out.push_str(&quote(&foreign_key.ref_table));
            out.push_str(" (");
            out.push_str(&quoted_list(&foreign_key.ref_columns));
            out.push(')');
            if let Some(action) = &foreign_key.on_delete {
                out.push_str(" ON DELETE ");
                out.push_str(sql_action(action));
            }
            if let Some(action) = &foreign_key.on_update {
                out.push_str(" ON UPDATE ");
                out.push_str(sql_action(action));
            }
        }
        out.push_str("\n);");
        for index in &self.indexes {
            out.push('\n');
            out.push_str("CREATE ");
            if index.unique {
                out.push_str("UNIQUE ");
            }
            out.push_str("INDEX IF NOT EXISTS ");
            out.push_str(&quote(&index.name));
            out.push_str(" ON ");
            out.push_str(&quote(&self.name));
            out.push_str(" (");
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
            out.push_str(&columns);
            out.push_str(");");
        }
        out
    }
}

/// Map a Prisma referential action to the SQL keyword.
fn sql_action(action: &str) -> &'static str {
    match action {
        "Cascade" | "CASCADE" => "CASCADE",
        "Restrict" | "RESTRICT" => "RESTRICT",
        "NoAction" | "NO ACTION" => "NO ACTION",
        "SetNull" | "SET NULL" => "SET NULL",
        "SetDefault" | "SET DEFAULT" => "SET DEFAULT",
        _ => "NO ACTION",
    }
}

pub fn quote(identifier: &str) -> String {
    let mut out = String::with_capacity(identifier.len() + 2);
    out.push('"');
    for ch in identifier.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn quoted_list(values: &[String]) -> String {
    values
        .iter()
        .map(|value| quote(value))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users() -> Table {
        Table {
            name: "User".into(),
            columns: vec![
                Column {
                    name: "id".into(),
                    ty: ColumnType::Integer,
                    nullable: false,
                    default: None,
                    auto_increment: true,
                },
                Column {
                    name: "email".into(),
                    ty: ColumnType::Text,
                    nullable: false,
                    default: None,
                    auto_increment: false,
                },
            ],
            primary_key: vec!["id".into()],
            unique: vec![vec!["email".into()]],
            foreign_keys: Vec::new(),
            indexes: Vec::new(),
        }
    }

    #[test]
    fn renders_sqlite_create_table() {
        let sql = users().render_create("sqlite");
        assert!(sql.contains("\"id\" INTEGER PRIMARY KEY AUTOINCREMENT"));
        assert!(sql.contains("\"email\" TEXT NOT NULL"));
        assert!(sql.contains("UNIQUE (\"email\")"));
    }

    #[test]
    fn renders_postgres_serial() {
        let sql = users().render_create("postgresql");
        assert!(sql.contains("\"id\" SERIAL PRIMARY KEY"));
        assert!(sql.contains("\"email\" TEXT NOT NULL"));
    }

    #[test]
    fn renders_referential_actions_as_sql_keywords() {
        let mut table = users();
        table.foreign_keys.push(ForeignKey {
            columns: vec!["email".into()],
            ref_table: "Team".into(),
            ref_columns: vec!["email".into()],
            on_delete: Some("SetNull".into()),
            on_update: Some("Cascade".into()),
        });
        let sql = table.render_create("postgresql");
        assert!(sql.contains("ON DELETE SET NULL"), "{sql}");
        assert!(sql.contains("ON UPDATE CASCADE"), "{sql}");
        assert!(!sql.contains("SetNull"), "{sql}");
    }

    #[test]
    fn quotes_dangerous_identifiers() {
        let mut table = users();
        table.name = "x\"; DROP TABLE users; --".into();
        let sql = table.render_create("postgresql");
        assert!(sql.contains("\"x\"\"; DROP TABLE users; --\""));
    }

    #[test]
    fn renders_enum_columns_per_dialect() {
        let enum_type = EnumType {
            name: "Role".into(),
            values: vec!["USER".into(), "ADMIN".into()],
        };
        let mut table = users();
        table.columns.push(Column {
            name: "role".into(),
            ty: ColumnType::Enum(enum_type),
            nullable: false,
            default: None,
            auto_increment: false,
        });
        let postgres = table.render_create("postgresql");
        assert!(
            postgres.contains("\"role\" \"Role\" NOT NULL"),
            "{postgres}"
        );
        let sqlite = table.render_create("sqlite");
        assert!(sqlite.contains("\"role\" TEXT NOT NULL"), "{sqlite}");
    }

    #[test]
    fn creates_enum_types_for_postgres_only() {
        let enum_type = EnumType {
            name: "Role".into(),
            values: vec!["USER".into(), "ADMIN".into()],
        };
        let mut table = users();
        table.columns.push(Column {
            name: "role".into(),
            ty: ColumnType::Enum(enum_type.clone()),
            nullable: false,
            default: None,
            auto_increment: false,
        });
        let types = enum_types(std::slice::from_ref(&table));
        assert_eq!(types, vec![enum_type.clone()]);
        assert_eq!(
            types[0].render_create("postgresql").unwrap(),
            "CREATE TYPE \"Role\" AS ENUM ('USER', 'ADMIN')"
        );
        assert!(types[0].render_create("sqlite").is_none());
    }
}
