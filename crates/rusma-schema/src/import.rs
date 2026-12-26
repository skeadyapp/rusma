//! SQL DDL importer and Prisma schema emitter.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write;

use crate::ddl::{Column, ColumnType, EnumType, ForeignKey, Index, IndexColumn, Table};
use crate::formatter::quote_string;

#[derive(Debug, Clone, PartialEq)]
enum Tok<'a> {
    Word(&'a str),
    QuotedIdent(Cow<'a, str>),
    Str(Cow<'a, str>),
    Number(&'a str),
    Sym(char),
}

impl Tok<'_> {
    fn word(&self) -> Option<&str> {
        match self {
            Tok::Word(value) => Some(value),
            _ => None,
        }
    }

    fn ident(&self) -> Option<&str> {
        match self {
            Tok::Word(value) => Some(value),
            Tok::QuotedIdent(value) => Some(value),
            _ => None,
        }
    }
}

pub fn parse_sql(input: &str) -> Result<Vec<Table>, String> {
    let tokens = lex(input)?;
    let mut enums: Vec<EnumType> = Vec::new();
    // Pre-scan `CREATE TYPE ... AS ENUM` so column definitions can resolve the
    // type names even when the type is declared after the table.
    collect_enum_types(&tokens, &mut enums)?;
    let mut tables: Vec<Table> = Vec::new();
    let mut indexes: Vec<(String, Index)> = Vec::new();
    let mut position = 0;
    while position < tokens.len() {
        match tokens.get(position) {
            Some(Tok::Word(keyword)) if keyword.eq_ignore_ascii_case("CREATE") => {
                position += 1;
                if matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("TABLE"))
                {
                    let (table, next) = parse_create_table(&tokens, position + 1, &enums)?;
                    tables.push(table);
                    position = next;
                } else if matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("UNIQUE") || value.eq_ignore_ascii_case("INDEX"))
                {
                    let unique = matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("UNIQUE"));
                    if unique {
                        position += 1;
                    }
                    let (table, index, next) = parse_create_index(&tokens, position + 1, unique)?;
                    if let Some(table) = table {
                        indexes.push((table, index));
                    }
                    position = next;
                } else {
                    position = skip_statement(&tokens, position);
                }
            }
            Some(_) => position += 1,
            None => break,
        }
    }
    for (table_name, index) in indexes {
        if let Some(table) = tables.iter_mut().find(|table| table.name == table_name) {
            table.indexes.push(index);
        }
    }
    Ok(tables)
}

/// Read `CREATE TYPE <name> AS ENUM (...)` statements into their labels.
fn collect_enum_types(tokens: &[Tok<'_>], enums: &mut Vec<EnumType>) -> Result<(), String> {
    let mut position = 0;
    while position < tokens.len() {
        let is_create_type = matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("CREATE"))
            && matches!(tokens.get(position + 1), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("TYPE"));
        if !is_create_type {
            position += 1;
            continue;
        }
        let mut cursor = position + 2;
        if matches!(tokens.get(cursor), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("IF"))
        {
            cursor += 1;
            if matches!(tokens.get(cursor), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("NOT"))
            {
                cursor += 1;
            }
            if matches!(tokens.get(cursor), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("EXISTS"))
            {
                cursor += 1;
            }
        }
        let name = parse_qualified_name(tokens, &mut cursor, "CREATE TYPE")?;
        let is_enum = matches!(tokens.get(cursor), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("AS"))
            && matches!(tokens.get(cursor + 1), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("ENUM"))
            && matches!(tokens.get(cursor + 2), Some(Tok::Sym('(')));
        if !is_enum {
            position = skip_statement(tokens, position + 1);
            continue;
        }
        let mut values = Vec::new();
        let mut index = cursor + 3;
        while let Some(token) = tokens.get(index) {
            match token {
                Tok::Str(value) => values.push(value.to_string()),
                Tok::Sym(')') => break,
                _ => {}
            }
            index += 1;
        }
        enums.push(EnumType { name, values });
        position = index + 1;
    }
    Ok(())
}

/// Read an identifier, optionally prefixed by the `public.` schema that
/// `pg_dump` emits for every object. Other schemas have no representation in
/// the generated schema and are rejected instead of silently merged.
fn parse_qualified_name(
    tokens: &[Tok<'_>],
    position: &mut usize,
    context: &str,
) -> Result<String, String> {
    let first = tokens
        .get(*position)
        .and_then(Tok::ident)
        .ok_or_else(|| format!("{context} needs a name"))?;
    *position += 1;
    if matches!(tokens.get(*position), Some(Tok::Sym('.'))) {
        if !first.eq_ignore_ascii_case("public") {
            return Err(format!(
                "{context} uses schema `{first}`; only the `public` schema can be imported"
            ));
        }
        *position += 1;
        let name = tokens
            .get(*position)
            .and_then(Tok::ident)
            .ok_or_else(|| format!("{context} is missing a name after `public.`"))?;
        *position += 1;
        Ok(name.to_string())
    } else {
        Ok(first.to_string())
    }
}

fn parse_create_table(
    tokens: &[Tok<'_>],
    mut position: usize,
    enums: &[EnumType],
) -> Result<(Table, usize), String> {
    if matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("IF")) {
        position += 1;
        if matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("NOT"))
        {
            position += 1;
        }
        if matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("EXISTS"))
        {
            position += 1;
        }
    }
    let name = parse_qualified_name(tokens, &mut position, "CREATE TABLE")?;
    if !matches!(tokens.get(position), Some(Tok::Sym('('))) {
        return Err(format!("CREATE TABLE {name} is missing `(`"));
    }
    position += 1;
    let mut table = Table {
        name,
        columns: Vec::new(),
        primary_key: Vec::new(),
        unique: Vec::new(),
        foreign_keys: Vec::new(),
        indexes: Vec::new(),
    };
    let mut depth = 0usize;
    let mut start = position;
    let mut closed = false;
    while let Some(token) = tokens.get(position) {
        match token {
            Tok::Sym('(') => depth += 1,
            Tok::Sym(')') if depth == 0 => {
                if start < position {
                    parse_definition(&tokens[start..position], &mut table, enums)?;
                }
                position += 1;
                closed = true;
                break;
            }
            Tok::Sym(')') => depth = depth.saturating_sub(1),
            Tok::Sym(',') if depth == 0 => {
                parse_definition(&tokens[start..position], &mut table, enums)?;
                start = position + 1;
            }
            _ => {}
        }
        position += 1;
    }
    if !closed {
        return Err(format!(
            "CREATE TABLE {} is missing closing `)`",
            table.name
        ));
    }
    while matches!(tokens.get(position), Some(Tok::Sym(';'))) {
        position += 1;
    }
    Ok((table, position))
}

fn parse_create_index(
    tokens: &[Tok<'_>],
    mut position: usize,
    unique: bool,
) -> Result<(Option<String>, Index, usize), String> {
    if matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("IF")) {
        position += 2;
        if matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("EXISTS"))
        {
            position += 1;
        }
    }
    let name = tokens
        .get(position)
        .and_then(Tok::ident)
        .ok_or_else(|| "CREATE INDEX needs a name".to_string())?
        .to_string();
    position += 1;
    if !matches!(tokens.get(position), Some(Tok::Word(value)) if value.eq_ignore_ascii_case("ON")) {
        return Err(format!("CREATE INDEX {name} is missing ON"));
    }
    position += 1;
    let table = parse_qualified_name(tokens, &mut position, "CREATE INDEX")?;
    if !matches!(tokens.get(position), Some(Tok::Sym('('))) {
        return Err(format!("CREATE INDEX {name} is missing a column list"));
    }
    position += 1;
    let mut columns: Vec<IndexColumn> = Vec::new();
    let mut depth = 0usize;
    let mut skip_next = false;
    let mut unsupported = false;
    while let Some(token) = tokens.get(position) {
        match token {
            Tok::Sym('(') => {
                unsupported = true;
                depth += 1;
            }
            Tok::Sym(')') if depth == 0 => {
                position += 1;
                break;
            }
            Tok::Sym(')') => depth -= 1,
            Tok::Sym(',') if depth == 0 => {}
            Tok::Word(value) if value.eq_ignore_ascii_case("COLLATE") => skip_next = true,
            Tok::Word(value) if depth == 0 && value.eq_ignore_ascii_case("DESC") && !skip_next => {
                if let Some(column) = columns.last_mut() {
                    column.descending = true;
                }
            }
            Tok::Word(_) | Tok::QuotedIdent(_) if depth == 0 => {
                if matches!(tokens.get(position + 1), Some(Tok::Sym('('))) {
                    // `lower(email)` and friends are expression indexes.
                    unsupported = true;
                } else if skip_next {
                    skip_next = false;
                } else if let Some(value) = token.ident()
                    && !is_index_modifier(value)
                {
                    columns.push(IndexColumn {
                        name: value.to_string(),
                        descending: false,
                    });
                }
            }
            // Operators and nested parentheses only appear in expressions,
            // which Prisma indexes cannot express.
            _ => unsupported = true,
        }
        position += 1;
    }
    // A predicate or included-column list follows the key list. Prisma cannot
    // express either, so the index is skipped instead of misread.
    let mut look = position;
    while let Some(token) = tokens.get(look) {
        match token {
            Tok::Sym(';') => break,
            Tok::Word(value)
                if value.eq_ignore_ascii_case("WHERE") || value.eq_ignore_ascii_case("INCLUDE") =>
            {
                unsupported = true;
            }
            _ => {}
        }
        look += 1;
    }
    while matches!(tokens.get(position), Some(Tok::Sym(';'))) {
        position += 1;
    }
    if unsupported {
        return Ok((
            None,
            Index {
                name,
                columns: Vec::new(),
                unique,
            },
            position,
        ));
    }
    Ok((
        Some(table),
        Index {
            name,
            columns,
            unique,
        },
        position,
    ))
}

fn is_index_modifier(value: &str) -> bool {
    value.eq_ignore_ascii_case("ASC")
        || value.eq_ignore_ascii_case("DESC")
        || value.eq_ignore_ascii_case("NULLS")
        || value.eq_ignore_ascii_case("FIRST")
        || value.eq_ignore_ascii_case("LAST")
        || value.ends_with("_ops")
}

fn skip_statement(tokens: &[Tok<'_>], start: usize) -> usize {
    // A trigger body contains semicolons; only `END;` closes the statement.
    let trigger = tokens
        .get(start)
        .and_then(Tok::ident)
        .is_some_and(|value| value.eq_ignore_ascii_case("TRIGGER"))
        || tokens
            .get(start + 1)
            .and_then(Tok::ident)
            .is_some_and(|value| value.eq_ignore_ascii_case("TRIGGER"));
    let mut position = start;
    let mut last_word: Option<&str> = None;
    while let Some(token) = tokens.get(position) {
        position += 1;
        match token {
            Tok::Sym(';') => {
                let closed =
                    !trigger || last_word.is_some_and(|value| value.eq_ignore_ascii_case("END"));
                if closed {
                    break;
                }
            }
            Tok::Word(value) => last_word = Some(value),
            _ => {}
        }
    }
    position
}

fn parse_definition(
    tokens: &[Tok<'_>],
    table: &mut Table,
    enums: &[EnumType],
) -> Result<(), String> {
    if tokens.is_empty() {
        return Ok(());
    }
    let mut position = 0;
    if matches!(tokens.get(position).and_then(Tok::word), Some(value) if value.eq_ignore_ascii_case("CONSTRAINT"))
    {
        position += 2;
    }
    if let Some(first) = tokens.get(position).and_then(Tok::word) {
        if first.eq_ignore_ascii_case("PRIMARY") {
            if let Some(columns) = parenthesized_idents(tokens, position + 2) {
                table.primary_key = columns;
            }
            return Ok(());
        }
        if first.eq_ignore_ascii_case("UNIQUE") {
            if let Some(columns) = parenthesized_idents(tokens, position + 1) {
                table.unique.push(columns);
            }
            return Ok(());
        }
        if first.eq_ignore_ascii_case("FOREIGN") {
            return parse_foreign_key(tokens, position, table);
        }
        if first.eq_ignore_ascii_case("CHECK") || first.eq_ignore_ascii_case("EXCLUDE") {
            return Ok(());
        }
    }
    parse_column(tokens, table, enums)
}

fn parse_foreign_key(tokens: &[Tok<'_>], position: usize, table: &mut Table) -> Result<(), String> {
    let columns = parenthesized_idents(tokens, position + 2)
        .ok_or_else(|| format!("FOREIGN KEY on {} is missing columns", table.name))?;
    let mut cursor = position + 3;
    while cursor < tokens.len() {
        if matches!(tokens.get(cursor).and_then(Tok::word), Some(value) if value.eq_ignore_ascii_case("REFERENCES"))
        {
            cursor += 1;
            break;
        }
        cursor += 1;
    }
    let ref_table = parse_qualified_name(tokens, &mut cursor, "FOREIGN KEY")
        .map_err(|error| format!("FOREIGN KEY on {}: {error}", table.name))?;
    let ref_columns = parenthesized_idents(tokens, cursor).unwrap_or_default();
    let on_delete = find_action(tokens, cursor, "DELETE");
    let on_update = find_action(tokens, cursor, "UPDATE");
    table.foreign_keys.push(ForeignKey {
        columns,
        ref_table,
        ref_columns,
        on_delete,
        on_update,
    });
    Ok(())
}

/// Normalize a referential action from either Prisma or SQL to a Prisma name.
fn prisma_action(action: &str) -> Option<&'static str> {
    match action.to_ascii_lowercase().replace(' ', "").as_str() {
        "cascade" => Some("Cascade"),
        "restrict" => Some("Restrict"),
        "setnull" => Some("SetNull"),
        "setdefault" => Some("SetDefault"),
        _ => None,
    }
}

fn find_action(tokens: &[Tok<'_>], start: usize, action: &str) -> Option<String> {
    let mut position = start;
    while position + 2 < tokens.len() {
        if matches!(tokens.get(position).and_then(Tok::word), Some(value) if value.eq_ignore_ascii_case("ON"))
            && matches!(tokens.get(position + 1).and_then(Tok::word), Some(value) if value.eq_ignore_ascii_case(action))
        {
            let value = tokens.get(position + 2).and_then(Tok::word)?;
            let value = if value.eq_ignore_ascii_case("SET") {
                if let Some(next) = tokens.get(position + 3).and_then(Tok::word) {
                    format!("{value} {next}")
                } else {
                    value.to_string()
                }
            } else {
                value.to_string()
            };
            return Some(match value.to_ascii_lowercase().as_str() {
                "cascade" => "Cascade".into(),
                "restrict" => "Restrict".into(),
                "set null" => "SetNull".into(),
                "set default" => "SetDefault".into(),
                "no action" => "NoAction".into(),
                _ => value,
            });
        }
        position += 1;
    }
    None
}

fn parse_column(tokens: &[Tok<'_>], table: &mut Table, enums: &[EnumType]) -> Result<(), String> {
    let name = tokens
        .first()
        .and_then(Tok::ident)
        .ok_or_else(|| format!("column in {} has no name", table.name))?
        .to_string();
    let mut position = 1;
    let mut type_words = Vec::new();
    while let Some(token) = tokens.get(position) {
        match token {
            Tok::Word(value) if is_constraint_word(value) => break,
            Tok::Word(value) => type_words.push((*value).to_string()),
            Tok::Sym('(') => {
                let mut inner = String::from("(");
                position += 1;
                while let Some(inner_token) = tokens.get(position) {
                    match inner_token {
                        Tok::Sym(')') => {
                            inner.push(')');
                            break;
                        }
                        Tok::Number(value) => inner.push_str(value),
                        Tok::Sym(',') => inner.push(','),
                        Tok::Word(value) => inner.push_str(value),
                        _ => {}
                    }
                    position += 1;
                }
                type_words.push(inner);
            }
            Tok::QuotedIdent(value) => {
                // `TEXT[]` lexes the brackets as an empty quoted identifier,
                // because SQL Server-style `[name]` uses the same tokens.
                if value.is_empty() && !type_words.is_empty() {
                    if let Some(last) = type_words.last_mut() {
                        last.push_str("[]");
                    }
                } else {
                    type_words.push(value.to_string());
                }
            }
            // A schema-qualified type (`public."MoodProbe"`) keeps only the
            // final segment.
            Tok::Sym('.') => {
                type_words.clear();
            }
            _ => break,
        }
        position += 1;
    }
    let type_sql = type_words.join(" ");
    let mut column = Column {
        name,
        ty: map_column_type(&type_sql, enums),
        nullable: true,
        default: None,
        auto_increment: type_sql.to_ascii_lowercase().contains("serial"),
    };
    let mut primary = false;
    while position < tokens.len() {
        match tokens.get(position) {
            Some(Tok::Word(value)) if value.eq_ignore_ascii_case("NOT") => {
                if matches!(tokens.get(position + 1).and_then(Tok::word), Some(next) if next.eq_ignore_ascii_case("NULL"))
                {
                    column.nullable = false;
                    position += 2;
                    continue;
                }
            }
            Some(Tok::Word(value)) if value.eq_ignore_ascii_case("NULL") => {
                column.nullable = true;
            }
            Some(Tok::Word(value)) if value.eq_ignore_ascii_case("PRIMARY") => {
                primary = true;
                column.nullable = false;
                position += 2;
                continue;
            }
            Some(Tok::Word(value)) if value.eq_ignore_ascii_case("UNIQUE") => {
                table.unique.push(vec![column.name.clone()]);
            }
            Some(Tok::Word(value))
                if value.eq_ignore_ascii_case("AUTOINCREMENT")
                    || value.eq_ignore_ascii_case("AUTO_INCREMENT") =>
            {
                column.auto_increment = true;
            }
            Some(Tok::Word(value)) if value.eq_ignore_ascii_case("DEFAULT") => {
                position += 1;
                let start = position;
                let mut depth = 0usize;
                while position < tokens.len() {
                    match tokens.get(position) {
                        Some(Tok::Sym('(')) => depth += 1,
                        Some(Tok::Sym(')')) if depth > 0 => depth -= 1,
                        Some(Tok::Word(value)) if depth == 0 && is_constraint_word(value) => break,
                        _ => {}
                    }
                    position += 1;
                }
                column.default = Some(format_default(&tokens[start..position]));
                continue;
            }
            Some(Tok::Word(value)) if value.eq_ignore_ascii_case("REFERENCES") => {
                position += 1;
                let ref_table = parse_qualified_name(tokens, &mut position, "REFERENCES")?;
                let ref_columns = parenthesized_idents(tokens, position).unwrap_or_default();
                table.foreign_keys.push(ForeignKey {
                    columns: vec![column.name.clone()],
                    ref_table,
                    ref_columns,
                    on_delete: find_action(tokens, position, "DELETE"),
                    on_update: find_action(tokens, position, "UPDATE"),
                });
                continue;
            }
            _ => {}
        }
        position += 1;
    }
    if primary {
        table.primary_key = vec![column.name.clone()];
    }
    table.columns.push(column);
    Ok(())
}

fn parenthesized_idents(tokens: &[Tok<'_>], start: usize) -> Option<Vec<String>> {
    let mut position = start;
    while position < tokens.len() && !matches!(tokens.get(position), Some(Tok::Sym('('))) {
        position += 1;
    }
    if position >= tokens.len() {
        return None;
    }
    position += 1;
    let mut values = Vec::new();
    while let Some(token) = tokens.get(position) {
        match token {
            Tok::Sym(')') => break,
            Tok::Sym(',') => {}
            Tok::Word(_) | Tok::QuotedIdent(_) => {
                if let Some(value) = token.ident() {
                    values.push(value.to_string());
                }
            }
            _ => {}
        }
        position += 1;
    }
    Some(values)
}

fn is_constraint_word(value: &str) -> bool {
    [
        "PRIMARY",
        "NOT",
        "NULL",
        "UNIQUE",
        "DEFAULT",
        "REFERENCES",
        "CHECK",
        "GENERATED",
        "AUTOINCREMENT",
        "AUTO_INCREMENT",
        "COLLATE",
        "CONSTRAINT",
        "COMMENT",
    ]
    .iter()
    .any(|candidate| value.eq_ignore_ascii_case(candidate))
}

/// Map a column type, resolving names declared by `CREATE TYPE ... AS ENUM`.
fn map_column_type(value: &str, enums: &[EnumType]) -> ColumnType {
    let trimmed = value.trim();
    if let Some(inner) = trimmed.strip_suffix("[]") {
        return ColumnType::Array(Box::new(map_column_type(inner, enums)));
    }
    if let Some(enum_type) = enums
        .iter()
        .find(|enum_type| enum_type.name == trimmed)
        .or_else(|| {
            enums
                .iter()
                .find(|enum_type| enum_type.name.eq_ignore_ascii_case(trimmed))
        })
    {
        return ColumnType::Enum(enum_type.clone());
    }
    map_sql_type(trimmed)
}

pub fn map_sql_type(value: &str) -> ColumnType {
    let lower = value.to_ascii_lowercase();
    let base = lower.split('(').next().unwrap_or(&lower).trim();
    match base {
        "bigint" | "int8" | "bigserial" | "serial8" => return ColumnType::BigInt,
        "int" | "int2" | "int4" | "integer" | "smallint" | "serial" | "serial4" | "smallserial" => {
            return ColumnType::Integer;
        }
        "boolean" | "bool" => return ColumnType::Boolean,
        "double precision" | "double" | "float8" => return ColumnType::Double,
        "real" | "float4" => return ColumnType::Real,
        "float" => return ColumnType::Double,
        "numeric" | "decimal" | "money" => return ColumnType::Decimal,
        "date" => return ColumnType::Date,
        "time" | "timetz" | "time without time zone" | "time with time zone" => {
            return ColumnType::Time;
        }
        "timestamp"
        | "timestamptz"
        | "timestamp without time zone"
        | "timestamp with time zone"
        | "datetime" => return ColumnType::DateTime,
        "jsonb" => return ColumnType::Jsonb,
        "json" => return ColumnType::Json,
        "uuid" => return ColumnType::Uuid,
        _ => {}
    }
    if base.contains("char")
        || base.contains("text")
        || base.contains("clob")
        || base.contains("citext")
    {
        return ColumnType::Text;
    }
    if base.contains("blob") || base.contains("bytea") || base.contains("binary") {
        return ColumnType::Bytes;
    }
    ColumnType::Unsupported(value.to_string())
}

fn format_default(tokens: &[Tok<'_>]) -> String {
    let mut out = String::new();
    for token in tokens {
        match token {
            Tok::Str(value) => {
                out.push('\'');
                out.push_str(&value.replace('\'', "''"));
                out.push('\'');
            }
            Tok::Word(value) if value.eq_ignore_ascii_case("CURRENT_TIMESTAMP") => {
                out.push_str("CURRENT_TIMESTAMP");
            }
            Tok::Word(value) | Tok::Number(value) => {
                if !out.is_empty() && !out.ends_with('(') && !out.ends_with(':') {
                    out.push(' ');
                }
                out.push_str(value);
            }
            Tok::QuotedIdent(value) => {
                out.push('"');
                out.push_str(&value.replace('"', "\"\""));
                out.push('"');
            }
            Tok::Sym(ch) => out.push(*ch),
        }
    }
    out
}

fn push_char_utf8(value: &mut Vec<u8>, ch: char) {
    let mut buffer = [0u8; 4];
    value.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
}

fn read_hex_escape(input: &str, position: &mut usize, digits: usize) -> Result<u32, String> {
    let mut value = 0u32;
    for _ in 0..digits {
        let ch = input[*position..]
            .chars()
            .next()
            .ok_or_else(|| "incomplete Unicode escape in string literal".to_string())?;
        let digit = ch
            .to_digit(16)
            .ok_or_else(|| "invalid Unicode escape in string literal".to_string())?;
        *position += ch.len_utf8();
        value = (value << 4) | digit;
    }
    Ok(value)
}

fn lex(input: &str) -> Result<Vec<Tok<'_>>, String> {
    let bytes = input.as_bytes();
    let mut tokens = Vec::new();
    let mut position = 0;
    while position < bytes.len() {
        let ch = input[position..].chars().next().expect("char boundary");
        if ch.is_whitespace() {
            position += ch.len_utf8();
            continue;
        }
        if ch == '-' && bytes.get(position + 1) == Some(&b'-') {
            while position < bytes.len() && bytes[position] != b'\n' {
                position += 1;
            }
            continue;
        }
        if ch == '/' && bytes.get(position + 1) == Some(&b'*') {
            position += 2;
            while position + 1 < bytes.len()
                && !(bytes[position] == b'*' && bytes[position + 1] == b'/')
            {
                position += 1;
            }
            position = (position + 2).min(bytes.len());
            continue;
        }
        match ch {
            'e' | 'E' if bytes.get(position + 1) == Some(&b'\'') => {
                // PostgreSQL escape string literal: E'it\'s'.
                position += 2;
                let mut value: Vec<u8> = Vec::new();
                let mut closed = false;
                while position < bytes.len() {
                    let current = input[position..].chars().next().expect("char boundary");
                    if current == '\\' && position + 1 < bytes.len() {
                        let next_position = position + 1;
                        let next = input[next_position..]
                            .chars()
                            .next()
                            .expect("char boundary");
                        position = next_position + next.len_utf8();
                        match next {
                            'b' => value.push(0x08),
                            'f' => value.push(0x0c),
                            'n' => value.push(b'\n'),
                            'r' => value.push(b'\r'),
                            't' => value.push(b'\t'),
                            'x' => {
                                let first = input[position..]
                                    .chars()
                                    .next()
                                    .and_then(|ch| ch.to_digit(16))
                                    .ok_or_else(|| {
                                        "invalid hexadecimal escape in string literal".to_string()
                                    })?;
                                position += 1;
                                let code = if let Some(second) = input[position..]
                                    .chars()
                                    .next()
                                    .and_then(|ch| ch.to_digit(16))
                                {
                                    position += 1;
                                    first * 16 + second
                                } else {
                                    first
                                };
                                value.push(code as u8);
                            }
                            '0'..='7' => {
                                let mut code = next as u32 - '0' as u32;
                                let mut digits = 1;
                                while digits < 3 {
                                    let Some(digit) = input[position..]
                                        .chars()
                                        .next()
                                        .and_then(|ch| ch.to_digit(8))
                                    else {
                                        break;
                                    };
                                    code = code * 8 + digit;
                                    position += 1;
                                    digits += 1;
                                }
                                if code > 255 {
                                    return Err(
                                        "octal escape out of range in string literal".into()
                                    );
                                }
                                value.push(code as u8);
                            }
                            'u' | 'U' => {
                                let digits = if next == 'u' { 4 } else { 8 };
                                let code = read_hex_escape(input, &mut position, digits)?;
                                let ch = char::from_u32(code).ok_or_else(|| {
                                    "invalid Unicode code point in string literal".to_string()
                                })?;
                                push_char_utf8(&mut value, ch);
                            }
                            // PostgreSQL takes any other escaped character
                            // literally (`\\` and `\'` land here too).
                            other => push_char_utf8(&mut value, other),
                        }
                        continue;
                    }
                    if current == '\'' {
                        if bytes.get(position + 1) == Some(&b'\'') {
                            value.push(b'\'');
                            position += 2;
                            continue;
                        }
                        position += 1;
                        closed = true;
                        break;
                    }
                    push_char_utf8(&mut value, current);
                    position += current.len_utf8();
                }
                if !closed {
                    return Err("unterminated string literal".into());
                }
                let value = String::from_utf8(value)
                    .map_err(|_| "invalid UTF-8 in escape string literal".to_string())?;
                tokens.push(Tok::Str(Cow::Owned(value)));
            }
            '"' | '`' => {
                let quote = ch;
                let quote_byte = quote as u8;
                let start = position + 1;
                let mut cursor = start;
                let mut segment = start;
                let mut owned: Option<String> = None;
                let mut end = bytes.len();
                while cursor < bytes.len() {
                    let current = input[cursor..].chars().next().expect("char boundary");
                    if current == quote {
                        if bytes.get(cursor + 1) == Some(&quote_byte) {
                            let value = owned.get_or_insert_with(String::new);
                            value.push_str(&input[segment..cursor]);
                            value.push(quote);
                            cursor += 2;
                            segment = cursor;
                            continue;
                        }
                        end = cursor;
                        cursor += 1;
                        break;
                    }
                    cursor += current.len_utf8();
                }
                position = cursor;
                let ident = match owned {
                    Some(mut value) => {
                        value.push_str(&input[segment..end]);
                        Cow::Owned(value)
                    }
                    None => Cow::Borrowed(&input[start..end]),
                };
                tokens.push(Tok::QuotedIdent(ident));
            }
            '[' => {
                let start = position + 1;
                let ident = match input[start..].find(']') {
                    Some(offset) => {
                        let end = start + offset;
                        position = end + 1;
                        Cow::Borrowed(&input[start..end])
                    }
                    None => {
                        position = bytes.len();
                        Cow::Borrowed(&input[start..])
                    }
                };
                tokens.push(Tok::QuotedIdent(ident));
            }
            '\'' => {
                let start = position + 1;
                let mut cursor = start;
                let mut segment = start;
                let mut owned: Option<String> = None;
                let mut closed = false;
                while cursor < bytes.len() {
                    let current = input[cursor..].chars().next().expect("char boundary");
                    if current == '\'' {
                        if bytes.get(cursor + 1) == Some(&b'\'') {
                            let value = owned.get_or_insert_with(String::new);
                            value.push_str(&input[segment..cursor]);
                            value.push('\'');
                            cursor += 2;
                            segment = cursor;
                            continue;
                        }
                        closed = true;
                        break;
                    }
                    cursor += current.len_utf8();
                }
                if !closed {
                    return Err("unterminated string literal".into());
                }
                let value = match owned {
                    Some(mut value) => {
                        value.push_str(&input[segment..cursor]);
                        Cow::Owned(value)
                    }
                    None => Cow::Borrowed(&input[start..cursor]),
                };
                position = cursor + 1;
                tokens.push(Tok::Str(value));
            }
            '$' if dollar_quote_tag(input, position).is_some() => {
                let tag = dollar_quote_tag(input, position).unwrap_or_default();
                let start = position + tag.len();
                if let Some(offset) = input[start..].find(tag) {
                    tokens.push(Tok::Str(Cow::Borrowed(&input[start..start + offset])));
                    position = start + offset + tag.len();
                } else {
                    tokens.push(Tok::Str(Cow::Borrowed(&input[start..])));
                    position = bytes.len();
                }
            }
            '(' | ')' | ',' | ';' | '.' | '=' | ':' => {
                tokens.push(Tok::Sym(ch));
                position += 1;
            }
            _ if ch.is_ascii_punctuation()
                && ch != '_'
                && ch != '$'
                && !(ch == '-'
                    && bytes
                        .get(position + 1)
                        .is_some_and(|next| next.is_ascii_digit())) =>
            {
                // Operators in partial index predicates (`>`, `!=`, `||`, ...)
                // are still tokens; parse_create_index marks them unsupported.
                tokens.push(Tok::Sym(ch));
                position += 1;
            }
            _ if ch.is_ascii_digit()
                || (ch == '-'
                    && bytes
                        .get(position + 1)
                        .is_some_and(|next| next.is_ascii_digit())) =>
            {
                let start = position;
                if ch == '-' {
                    position += 1;
                }
                while position < bytes.len()
                    && (bytes[position].is_ascii_digit() || bytes[position] == b'.')
                {
                    position += 1;
                }
                tokens.push(Tok::Number(&input[start..position]));
            }
            _ if ch.is_alphabetic() || ch == '_' || ch == '$' => {
                let start = position;
                while position < bytes.len() {
                    let current = input[position..].chars().next().expect("char boundary");
                    if current.is_alphanumeric() || current == '_' || current == '$' {
                        position += current.len_utf8();
                    } else {
                        break;
                    }
                }
                tokens.push(Tok::Word(&input[start..position]));
            }
            _ => {
                // Non-table statements may contain symbols outside the
                // table/index subset. Keep them as tokens so parse_sql can
                // skip the statement instead of rejecting the whole file.
                tokens.push(Tok::Sym(ch));
                position += ch.len_utf8();
            }
        }
    }
    Ok(tokens)
}

fn dollar_quote_tag(input: &str, start: usize) -> Option<&str> {
    let mut end = start + 1;
    for (offset, ch) in input[start + 1..].char_indices() {
        if ch.is_alphanumeric() || ch == '_' {
            end = start + 1 + offset + ch.len_utf8();
        } else {
            break;
        }
    }
    if input[end..].starts_with('$') {
        Some(&input[start..=end])
    } else {
        None
    }
}

struct RelationMeta {
    child_table: String,
    target_table: String,
    child_field: String,
    parent_field: String,
    relation_name: Option<String>,
    fk_columns: Vec<String>,
    ref_columns: Vec<String>,
    on_delete: Option<String>,
    on_update: Option<String>,
}

fn relation_optional(table: &Table, columns: &[String]) -> bool {
    !columns.is_empty()
        && columns
            .iter()
            .all(|name| table.column(name).is_some_and(|column| column.nullable))
}

pub fn to_prisma_schema(tables: &[Table], provider: &str) -> String {
    let mut model_names: HashMap<String, String> = HashMap::new();
    let mut used_names: HashMap<String, usize> = HashMap::new();
    for table in tables {
        let base = pascal_case(&singularize(&table.name));
        let count = used_names.entry(base.clone()).or_insert(0);
        let name = if *count == 0 {
            base.clone()
        } else {
            format!("{base}{}", *count + 1)
        };
        *count += 1;
        model_names.insert(table.name.clone(), name);
    }

    let mut relation_metas: Vec<RelationMeta> = Vec::new();
    for table in tables {
        let mut per_target: HashMap<&str, usize> = HashMap::new();
        for foreign_key in &table.foreign_keys {
            *per_target
                .entry(foreign_key.ref_table.as_str())
                .or_insert(0) += 1;
        }
        for foreign_key in &table.foreign_keys {
            if !model_names.contains_key(&foreign_key.ref_table) {
                continue;
            }
            let count = per_target
                .get(foreign_key.ref_table.as_str())
                .copied()
                .unwrap_or(1);
            let mut child_field = prisma_ident(&singularize(&foreign_key.ref_table));
            let mut parent_field = prisma_ident(&pluralize(&table.name));
            let relation_name = if count > 1 {
                let suffix = prisma_ident(&foreign_key.columns.join("_"));
                child_field = format!("{child_field}_{suffix}");
                parent_field = format!("{parent_field}_{suffix}");
                Some(format!(
                    "{}_{}",
                    model_names.get(&table.name).cloned().unwrap_or_default(),
                    foreign_key.columns.join("_")
                ))
            } else {
                None
            };
            relation_metas.push(RelationMeta {
                child_table: table.name.clone(),
                target_table: foreign_key.ref_table.clone(),
                child_field,
                parent_field,
                relation_name,
                fk_columns: foreign_key.columns.clone(),
                ref_columns: foreign_key.ref_columns.clone(),
                on_delete: foreign_key.on_delete.clone(),
                on_update: foreign_key.on_update.clone(),
            });
        }
    }

    let mut out = String::new();
    let _ = writeln!(out, "datasource db {{");
    let _ = writeln!(out, "  provider = \"{provider}\"");
    let _ = writeln!(out, "}}\n");

    if provider == "postgresql" {
        for enum_type in crate::ddl::enum_types(tables) {
            let name = prisma_ident(&enum_type.name);
            let _ = writeln!(out, "enum {name} {{");
            for value in &enum_type.values {
                let variant = prisma_enum_value(value);
                if variant == *value {
                    let _ = writeln!(out, "  {variant}");
                } else {
                    let _ = writeln!(out, "  {variant} @map({})", quote_string(value));
                }
            }
            if name != enum_type.name {
                let _ = writeln!(out, "  @@map({})", quote_string(&enum_type.name));
            }
            let _ = writeln!(out, "}}\n");
        }
    }

    for table in tables {
        let model = model_names.get(&table.name).unwrap();
        let _ = writeln!(out, "model {model} {{");
        let mut field_names: HashMap<String, String> = HashMap::new();
        let mut used_fields: Vec<String> = Vec::new();
        for column in &table.columns {
            let mut field = prisma_ident(&column.name);
            let mut suffix = 2;
            while used_fields.contains(&field) {
                field = format!("{}_{suffix}", prisma_ident(&column.name));
                suffix += 1;
            }
            used_fields.push(field.clone());
            field_names.insert(column.name.clone(), field.clone());
            let ty = prisma_type(&column.ty, provider);
            let optional = column.nullable && !table.primary_key.contains(&column.name);
            let mut annotations = Vec::new();
            if table.primary_key.len() == 1 && table.primary_key[0] == column.name {
                annotations.push("@id".to_string());
            }
            if column.auto_increment {
                annotations.push("@default(autoincrement())".to_string());
            } else if let Some(default) = &column.default
                && let Some(value) = prisma_default_for(&column.ty, default)
            {
                annotations.push(format!("@default({value})"));
            }
            if table
                .unique
                .iter()
                .any(|unique| unique.len() == 1 && unique[0] == column.name)
            {
                annotations.push("@unique".to_string());
            }
            if field != column.name {
                annotations.push(format!("@map({})", quote_string(&column.name)));
            }
            let type_suffix = if optional { "?" } else { "" };
            // Prisma puts the optional marker on the scalar, before any
            // attribute: `DateTime? @db.Date`, not `DateTime @db.Date?`.
            let (type_base, type_attribute) = match ty.split_once(' ') {
                Some((base, attribute)) => (base, format!(" {attribute}")),
                None => (ty.as_str(), String::new()),
            };
            let _ = writeln!(
                out,
                "  {field} {type_base}{type_suffix}{type_attribute}{}",
                if annotations.is_empty() {
                    String::new()
                } else {
                    format!(" {}", annotations.join(" "))
                }
            );
        }

        for relation in relation_metas
            .iter()
            .filter(|relation| relation.child_table == table.name)
        {
            let target_model = model_names.get(&relation.target_table).unwrap();
            let mut field = relation.child_field.clone();
            while used_fields.contains(&field) {
                field.push('_');
            }
            used_fields.push(field.clone());
            let fields = relation
                .fk_columns
                .iter()
                .map(|column| {
                    field_names
                        .get(column)
                        .cloned()
                        .unwrap_or_else(|| prisma_ident(column))
                })
                .collect::<Vec<_>>();
            let references = relation
                .ref_columns
                .iter()
                .map(|column| prisma_ident(column))
                .collect::<Vec<_>>();
            let name = relation
                .relation_name
                .as_ref()
                .map(|name| format!("{name:?}, "))
                .unwrap_or_default();
            let mut action = String::new();
            if let Some(value) = relation.on_delete.as_deref().and_then(prisma_action) {
                let _ = write!(action, ", onDelete: {value}");
            }
            if let Some(value) = relation.on_update.as_deref().and_then(prisma_action) {
                let _ = write!(action, ", onUpdate: {value}");
            }
            let _ = writeln!(
                out,
                "  {field} {target_model}{} @relation({name}fields: [{}], references: [{}]{action})",
                if relation_optional(table, &relation.fk_columns) {
                    "?"
                } else {
                    ""
                },
                fields.join(", "),
                references.join(", ")
            );
        }

        for relation in relation_metas
            .iter()
            .filter(|relation| relation.target_table == table.name)
        {
            let child_model = model_names.get(&relation.child_table).unwrap();
            let mut field = relation.parent_field.clone();
            while used_fields.contains(&field) {
                field.push('_');
            }
            used_fields.push(field.clone());
            let name = relation
                .relation_name
                .as_ref()
                .map(|name| format!("({name:?})"))
                .unwrap_or_default();
            let _ = writeln!(out, "  {field} {child_model}[] @relation{name}");
        }

        if table.primary_key.len() > 1 {
            let fields = table
                .primary_key
                .iter()
                .map(|column| {
                    field_names
                        .get(column)
                        .cloned()
                        .unwrap_or_else(|| prisma_ident(column))
                })
                .collect::<Vec<_>>();
            let _ = writeln!(out, "  @@id([{}])", fields.join(", "));
        }
        for unique in &table.unique {
            if unique.len() > 1 {
                let fields = unique
                    .iter()
                    .map(|column| {
                        field_names
                            .get(column)
                            .cloned()
                            .unwrap_or_else(|| prisma_ident(column))
                    })
                    .collect::<Vec<_>>();
                let _ = writeln!(out, "  @@unique([{}])", fields.join(", "));
            }
        }
        for index in &table.indexes {
            let names = index
                .columns
                .iter()
                .map(|column| {
                    field_names
                        .get(&column.name)
                        .cloned()
                        .unwrap_or_else(|| prisma_ident(&column.name))
                })
                .collect::<Vec<_>>();
            if index.unique {
                // A unique index is a uniqueness constraint in Prisma. The
                // sort modifier has no `@@unique` spelling, so it is omitted.
                let default_name = format!("{}_{}_key", model, names.join("_"));
                let map = if index.name == default_name {
                    String::new()
                } else {
                    format!(", map: {}", quote_string(&index.name))
                };
                let _ = writeln!(out, "  @@unique([{}]{map})", names.join(", "));
                continue;
            }
            let fields = index
                .columns
                .iter()
                .zip(&names)
                .map(|(column, name)| {
                    if column.descending {
                        format!("{name}(sort: Desc)")
                    } else {
                        name.clone()
                    }
                })
                .collect::<Vec<_>>();
            let default_name = format!("{}_{}_idx", table.name, names.join("_"));
            let map = if index.name == default_name {
                String::new()
            } else {
                format!(", map: {}", quote_string(&index.name))
            };
            let _ = writeln!(out, "  @@index([{}]{map})", fields.join(", "));
        }
        if table.primary_key.is_empty() && table.unique.is_empty() {
            let fields = table
                .columns
                .iter()
                .map(|column| {
                    field_names
                        .get(&column.name)
                        .cloned()
                        .unwrap_or_else(|| prisma_ident(&column.name))
                })
                .collect::<Vec<_>>();
            let _ = writeln!(out, "  @@unique([{}])", fields.join(", "));
        }
        if model != &table.name {
            let _ = writeln!(out, "  @@map({})", quote_string(&table.name));
        }
        let _ = writeln!(out, "}}\n");
    }
    out
}

fn prisma_type(ty: &ColumnType, provider: &str) -> String {
    match ty {
        ColumnType::Text => "String".into(),
        ColumnType::Integer => "Int".into(),
        ColumnType::BigInt => "BigInt".into(),
        ColumnType::Real | ColumnType::Double => "Float".into(),
        ColumnType::Boolean => "Boolean".into(),
        ColumnType::DateTime => "DateTime".into(),
        ColumnType::Date => {
            if provider == "postgresql" {
                "DateTime @db.Date".into()
            } else {
                "DateTime".into()
            }
        }
        ColumnType::Time => {
            if provider == "postgresql" {
                "DateTime @db.Time".into()
            } else {
                "DateTime".into()
            }
        }
        ColumnType::Json | ColumnType::Jsonb => "Json".into(),
        ColumnType::Bytes => "Bytes".into(),
        ColumnType::Uuid => {
            if provider == "postgresql" {
                "String @db.Uuid".into()
            } else {
                "String".into()
            }
        }
        ColumnType::Decimal => "Decimal".into(),
        ColumnType::Enum(value) => {
            if provider == "postgresql" {
                prisma_ident(&value.name)
            } else {
                "String".into()
            }
        }
        ColumnType::Array(inner) => match inner.as_ref() {
            ColumnType::Enum(value) => {
                if provider == "postgresql" {
                    format!("{}[]", prisma_ident(&value.name))
                } else {
                    "String".into()
                }
            }
            ColumnType::Uuid if provider == "postgresql" => "String[] @db.Uuid".into(),
            other => format!("{}[]", prisma_type(other, provider)),
        },
        ColumnType::Unsupported(_) => "String".into(),
    }
}

fn prisma_default_for(ty: &ColumnType, value: &str) -> Option<String> {
    if let ColumnType::Enum(enum_type) = ty {
        let label = strip_default_cast(value)?;
        let label = label
            .strip_prefix('\'')
            .and_then(|inner| inner.strip_suffix('\''))
            .map(|inner| inner.replace("''", "'"))?;
        // The variant name is what the generated `enum` block declares; a label
        // that is not a Prisma identifier got a sanitized name with `@map`.
        if !enum_type.values.contains(&label) {
            return None;
        }
        return Some(prisma_enum_value(&label));
    }
    prisma_default(value)
}

/// Drop the PostgreSQL `'...'::type` cast that `pg_get_expr` reports.
fn strip_default_cast(value: &str) -> Option<&str> {
    let trimmed = value.trim();
    let index = trimmed.rfind("::")?;
    let (head, cast) = trimmed.split_at(index);
    let cast = cast[2..].trim();
    let cast = cast
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(cast);
    if !cast.is_empty()
        && cast
            .chars()
            .all(|ch| ch.is_alphanumeric() || ch == '_' || ch == ' ')
    {
        Some(head.trim())
    } else {
        Some(trimmed)
    }
}

fn prisma_default(value: &str) -> Option<String> {
    let trimmed = strip_default_cast(value).unwrap_or(value);
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("NULL") {
        return None;
    }
    if trimmed.eq_ignore_ascii_case("CURRENT_TIMESTAMP")
        || trimmed.eq_ignore_ascii_case("now()")
        || trimmed.to_ascii_lowercase().contains("datetime('now')")
    {
        return Some("now()".into());
    }
    if trimmed.eq_ignore_ascii_case("gen_random_uuid()")
        || trimmed.eq_ignore_ascii_case("uuid_generate_v4()")
    {
        return Some("uuid()".into());
    }
    if trimmed.eq_ignore_ascii_case("true") || trimmed.eq_ignore_ascii_case("false") {
        return Some(trimmed.to_ascii_lowercase());
    }
    if trimmed.starts_with('\'') && trimmed.ends_with('\'') && trimmed.len() >= 2 {
        let inner = &trimmed[1..trimmed.len() - 1];
        return Some(quote_string(&inner.replace("''", "'")));
    }
    if trimmed
        .chars()
        .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == '-')
    {
        return Some(trimmed.to_string());
    }
    Some(format!("dbgenerated({})", quote_string(trimmed)))
}

fn pascal_case(value: &str) -> String {
    let mut out = String::new();
    let mut capitalize = true;
    for ch in value.chars() {
        if ch.is_alphanumeric() {
            if capitalize {
                out.extend(ch.to_uppercase());
                capitalize = false;
            } else {
                out.push(ch);
            }
        } else {
            capitalize = true;
        }
    }
    if out.is_empty() {
        out.push_str("Model");
    }
    if out.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

fn singularize(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.ends_with("ies") && value.len() > 3 {
        let mut out = value[..value.len() - 3].to_string();
        out.push('y');
        return out;
    }
    for suffix in ["sses", "shes", "ches", "xes", "zes"] {
        if lower.ends_with(suffix) {
            return value[..value.len() - 2].to_string();
        }
    }
    if lower.ends_with('s') && !lower.ends_with("ss") && value.len() > 1 {
        return value[..value.len() - 1].to_string();
    }
    value.to_string()
}

fn pluralize(value: &str) -> String {
    let lower = value.to_ascii_lowercase();
    if lower.ends_with('s') || lower.ends_with("sh") || lower.ends_with("ch") {
        format!("{value}es")
    } else if lower.ends_with('y')
        && value.chars().count() > 1
        && !matches!(
            value.chars().rev().nth(1),
            Some('a' | 'e' | 'i' | 'o' | 'u')
        )
    {
        format!("{}ies", &value[..value.len() - 1])
    } else {
        format!("{value}s")
    }
}

/// A valid Prisma enum value. Values that are not identifiers keep the
/// database label through `@map`.
fn prisma_enum_value(value: &str) -> String {
    let candidate = prisma_ident(value);
    let valid = candidate
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphabetic() || ch == '_')
        && candidate == value;
    if valid {
        candidate
    } else {
        format!("_{candidate}")
    }
}

fn prisma_ident(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push('_');
    }
    if out.chars().next().is_some_and(|ch| ch.is_ascii_digit()) {
        out.insert(0, '_');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_postgres_enum_types_and_date_time() {
        let sql = r#"
            CREATE TYPE "Mood" AS ENUM ('happy', 'very sad');
            CREATE TABLE "Entry" (
                "id" INTEGER PRIMARY KEY,
                "mood" "Mood" NOT NULL DEFAULT 'happy'::"Mood",
                "day" DATE NOT NULL,
                "at" TIME NOT NULL
            );
        "#;
        let tables = parse_sql(sql).unwrap();
        let entry = &tables[0];
        assert_eq!(
            entry.columns[1].ty,
            ColumnType::Enum(EnumType {
                name: "Mood".into(),
                values: vec!["happy".into(), "very sad".into()],
            })
        );
        assert_eq!(entry.columns[2].ty, ColumnType::Date);
        assert_eq!(entry.columns[3].ty, ColumnType::Time);
        assert_eq!(
            entry.columns[1].default.as_deref(),
            Some("'happy'::\"Mood\"")
        );

        let schema = to_prisma_schema(&tables, "postgresql");
        assert!(schema.contains("enum Mood {"), "{schema}");
        assert!(schema.contains("  happy"), "{schema}");
        assert!(schema.contains("@map(\"very sad\")"), "{schema}");
        assert!(schema.contains("@db.Date"), "{schema}");
        assert!(schema.contains("@db.Time"), "{schema}");
        assert!(schema.contains("@default(happy)"), "{schema}");
        crate::parse_and_validate(&schema).unwrap_or_else(|errors| panic!("{errors:?}\n{schema}"));
    }

    #[test]
    fn arrays_of_date_are_not_imported_as_enum_lists() {
        let sql = r#"
            CREATE TYPE "Mood" AS ENUM ('happy');
            CREATE TABLE "Entry" ("id" INTEGER PRIMARY KEY, "moods" "Mood"[] NOT NULL);
        "#;
        let tables = parse_sql(sql).unwrap();
        assert!(matches!(tables[0].columns[1].ty, ColumnType::Array(_)));
        let schema = to_prisma_schema(&tables, "postgresql");
        let errors = crate::parse_and_validate(&schema).unwrap_err();
        assert!(
            errors.iter().any(|error| error.code == "RUS0112"),
            "{errors:?}\n{schema}"
        );
    }

    #[test]
    fn parses_sqlite_tables() {
        let sql = r#"
            CREATE TABLE "User" (
                "id" INTEGER PRIMARY KEY AUTOINCREMENT,
                "email" TEXT NOT NULL UNIQUE,
                "name" TEXT,
                "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
            );
            CREATE TABLE "Post" (
                "id" INTEGER PRIMARY KEY AUTOINCREMENT,
                "title" TEXT NOT NULL,
                "authorId" INTEGER NOT NULL REFERENCES "User"("id") ON DELETE CASCADE
            );
            CREATE INDEX "Post_authorId_idx" ON "Post"("authorId");
        "#;
        let tables = parse_sql(sql).unwrap();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].columns.len(), 4);
        assert_eq!(tables[0].primary_key, vec!["id"]);
        assert_eq!(tables[1].foreign_keys.len(), 1);
        assert_eq!(tables[1].indexes.len(), 1);
    }

    #[test]
    fn referential_actions_round_trip_through_prisma() {
        let sql = r#"
            CREATE TABLE "User" ("id" INTEGER PRIMARY KEY);
            CREATE TABLE "Post" (
                "id" INTEGER PRIMARY KEY,
                "authorId" INTEGER,
                FOREIGN KEY ("authorId") REFERENCES "User"("id") ON DELETE SET NULL ON UPDATE CASCADE
            );
        "#;
        let tables = parse_sql(sql).unwrap();
        let foreign_key = &tables[1].foreign_keys[0];
        assert_eq!(foreign_key.on_delete.as_deref(), Some("SetNull"));
        assert_eq!(foreign_key.on_update.as_deref(), Some("Cascade"));

        let schema = to_prisma_schema(&tables, "sqlite");
        assert!(schema.contains("onDelete: SetNull"), "{schema}");
        assert!(schema.contains("onUpdate: Cascade"), "{schema}");
        assert!(crate::parse_and_validate(&schema).is_ok(), "{schema}");
    }

    #[test]
    fn maps_common_sql_types_without_substring_collisions() {
        assert_eq!(
            map_sql_type("interval"),
            ColumnType::Unsupported("interval".into())
        );
        assert_eq!(
            map_sql_type("point"),
            ColumnType::Unsupported("point".into())
        );
        assert_eq!(map_sql_type("serial"), ColumnType::Integer);
        assert_eq!(map_sql_type("smallserial"), ColumnType::Integer);
        assert_eq!(map_sql_type("bigserial"), ColumnType::BigInt);
        assert_eq!(map_sql_type("character varying(255)"), ColumnType::Text);
        assert_eq!(
            map_sql_type("timestamp with time zone"),
            ColumnType::DateTime
        );
    }

    #[test]
    fn quotes_string_defaults_as_prisma_strings() {
        let sql = r#"
            CREATE TABLE "Note" (
                "id" INTEGER PRIMARY KEY,
                "body" TEXT DEFAULT 'it''s'
            );
        "#;
        let schema = to_prisma_schema(&parse_sql(sql).unwrap(), "sqlite");
        assert!(schema.contains(r#"@default("it's")"#), "{schema}");
        assert!(crate::parse_and_validate(&schema).is_ok(), "{schema}");
    }

    #[test]
    fn reads_escape_string_literals() {
        let sql =
            r#"CREATE TABLE "T" ("id" INTEGER PRIMARY KEY, "note" TEXT DEFAULT E'it\'s fine');"#;
        let tables = parse_sql(sql).unwrap();
        let schema = to_prisma_schema(&tables, "postgresql");
        assert!(schema.contains(r#"@default("it's fine")"#), "{schema}");
    }

    #[test]
    fn parses_unquoted_identifiers_starting_with_underscore_or_dollar() {
        let sql = "CREATE TABLE _items (_id INTEGER PRIMARY KEY, $value TEXT, name$ TEXT);";
        let tables = parse_sql(sql).unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "_items");
        assert_eq!(
            tables[0]
                .columns
                .iter()
                .map(|column| column.name.as_str())
                .collect::<Vec<_>>(),
            vec!["_id", "$value", "name$"]
        );
        assert_eq!(tables[0].primary_key, vec!["_id"]);
    }

    #[test]
    fn decodes_postgres_escape_string_literals() {
        let tokens = lex(r#"E'\b\f\n\r\t\x41\101\u00e9\U0001F600\\\''"#).unwrap();
        assert_eq!(tokens.len(), 1, "{tokens:?}");
        assert!(
            matches!(&tokens[0], Tok::Str(value) if value == "\u{8}\u{c}\n\r\tAA\u{e9}\u{1f600}\\'"),
            "{tokens:?}"
        );
        assert!(lex(r#"E'\xZZ'"#).is_err());
        assert!(lex(r#"E'\u12'"#).is_err());
        assert!(lex(r#"E'\400'"#).is_err());
    }

    #[test]
    fn skips_partial_and_expression_indexes() {
        let sql = r#"
            CREATE TABLE "User" ("id" INTEGER PRIMARY KEY, "email" TEXT, "deletedAt" DATETIME);
            CREATE UNIQUE INDEX "User_email_active" ON "User" ("email") WHERE "deletedAt" IS NULL;
            CREATE INDEX "User_lower_email" ON "User" (lower("email"));
            CREATE INDEX "User_deleted_idx" ON "User" ("deletedAt", "email");
        "#;
        let tables = parse_sql(sql).unwrap();
        assert_eq!(tables[0].indexes.len(), 1, "{:?}", tables[0].indexes);
        let schema = to_prisma_schema(&tables, "sqlite");
        assert!(!schema.contains("@@unique"), "{schema}");
        assert!(!schema.contains("lower"), "{schema}");
        assert!(schema.contains("@@index([deletedAt, email]"), "{schema}");
    }

    #[test]
    fn skips_dollar_quoted_and_non_table_statements() {
        let sql = r#"
            CREATE TYPE "mood" AS ENUM ('happy', 'sad');
            CREATE FUNCTION "f"() RETURNS int AS $$ BEGIN RETURN 1; END; $$ LANGUAGE sql;
            CREATE TABLE "T" ("id" INTEGER PRIMARY KEY);
        "#;
        let tables = parse_sql(sql).unwrap();
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].name, "T");
    }

    #[test]
    fn skips_partial_indexes_with_operator_predicates() {
        let sql = r#"
            CREATE TABLE "T" (
                "id" INTEGER PRIMARY KEY,
                "a" INTEGER,
                "email" TEXT,
                "deleted_at" TEXT,
                "attempts" INTEGER
            );
            CREATE INDEX "T_a_pos" ON "T" ("a") WHERE a > 0;
            CREATE UNIQUE INDEX "T_email_active" ON "T" ("email")
                WHERE deleted_at IS NOT NULL AND attempts != 0;
            CREATE INDEX "T_expression" ON "T" ("a" + "attempts");
            CREATE INDEX "T_a_idx" ON "T" ("a");
        "#;
        let tables = parse_sql(sql).unwrap();
        let names = tables[0]
            .indexes
            .iter()
            .map(|index| index.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["T_a_idx"], "{names:?}");
    }

    #[test]
    fn unique_index_becomes_a_unique_constraint() {
        let sql = r#"
            CREATE TABLE "T" ("id" INTEGER PRIMARY KEY, "a" TEXT, "b" TEXT);
            CREATE UNIQUE INDEX "T_a_key" ON "T" ("a");
            CREATE UNIQUE INDEX "custom_name" ON "T" ("b");
        "#;
        let tables = parse_sql(sql).unwrap();
        let schema = to_prisma_schema(&tables, "postgresql");
        assert!(schema.contains("@@unique([a])"), "{schema}");
        assert!(
            schema.contains("@@unique([b], map: \"custom_name\")"),
            "{schema}"
        );
        assert!(!schema.contains("@@index"), "{schema}");
        assert!(crate::parse_and_validate(&schema).is_ok(), "{schema}");
    }

    #[test]
    fn ignores_index_sort_and_operator_tokens() {
        let sql = r#"
            CREATE TABLE "T" ("id" INTEGER PRIMARY KEY, "a" TEXT, "b" TEXT);
            CREATE INDEX "T_a_idx" ON "T" ("a" DESC, b text_pattern_ops);
        "#;
        let tables = parse_sql(sql).unwrap();
        assert_eq!(
            tables[0].indexes[0]
                .columns
                .iter()
                .map(|column| (column.name.as_str(), column.descending))
                .collect::<Vec<_>>(),
            vec![("a", true), ("b", false)]
        );
    }

    #[test]
    fn reads_postgres_casts_in_defaults() {
        let sql = r#"
            CREATE TABLE "J" (
                "id" INTEGER PRIMARY KEY,
                "doc" JSONB DEFAULT '{}'::jsonb
            );
        "#;
        let tables = parse_sql(sql).unwrap();
        assert_eq!(
            tables[0].column("doc").unwrap().default.as_deref(),
            Some("'{}'::jsonb")
        );
    }

    #[test]
    fn skips_trigger_bodies_without_treating_them_as_tables() {
        let sql = r#"
            CREATE TABLE "T" ("id" INTEGER PRIMARY KEY);
            CREATE TRIGGER "t_ai" AFTER INSERT ON "T" BEGIN UPDATE "T" SET "id" = "id"; END;
            CREATE TABLE "U" ("id" INTEGER PRIMARY KEY);
        "#;
        let tables = parse_sql(sql).unwrap();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[1].name, "U");
    }

    #[test]
    fn rejects_unclosed_create_table() {
        let error = parse_sql("CREATE TABLE \"T\" (\"id\" INTEGER PRIMARY KEY").unwrap_err();
        assert!(error.contains("closing"), "{error}");
        assert!(parse_sql("CREATE TABLE \"T\" (\"id\" INTEGER PRIMARY KEY,").is_err());
    }

    #[test]
    fn imports_public_schema_qualified_names() {
        let sql = r#"
            CREATE TABLE public."User" ("id" INTEGER PRIMARY KEY, "email" TEXT NOT NULL UNIQUE);
            CREATE TABLE public."Post" (
                "id" INTEGER PRIMARY KEY,
                "authorId" INTEGER NOT NULL REFERENCES public."User"("id")
            );
            CREATE INDEX "Post_authorId_idx" ON public."Post" ("authorId");
        "#;
        let tables = parse_sql(sql).unwrap();
        assert_eq!(tables.len(), 2);
        assert_eq!(tables[0].name, "User");
        assert_eq!(tables[1].foreign_keys[0].ref_table, "User");
        assert_eq!(tables[1].indexes.len(), 1);
        let schema = to_prisma_schema(&tables, "postgresql");
        assert!(schema.contains("@@index([authorId]"), "{schema}");
        assert!(crate::parse_and_validate(&schema).is_ok(), "{schema}");
    }

    #[test]
    fn rejects_non_public_schema_qualifiers() {
        let error =
            parse_sql("CREATE TABLE other.\"T\" (\"id\" INTEGER PRIMARY KEY);").unwrap_err();
        assert!(error.contains("public"), "{error}");
        let sql = r#"
            CREATE TABLE public."T" ("id" INTEGER PRIMARY KEY);
            CREATE INDEX "T_id_idx" ON other."T" ("id");
        "#;
        let error = parse_sql(sql).unwrap_err();
        assert!(error.contains("public"), "{error}");
    }

    #[test]
    fn emits_a_parseable_prisma_schema() {
        let sql = r#"
            CREATE TABLE "User" (
                "id" INTEGER PRIMARY KEY AUTOINCREMENT,
                "email" TEXT NOT NULL UNIQUE
            );
            CREATE TABLE "Post" (
                "id" INTEGER PRIMARY KEY AUTOINCREMENT,
                "title" TEXT NOT NULL,
                "authorId" INTEGER NOT NULL REFERENCES "User"("id") ON DELETE CASCADE
            );
        "#;
        let schema = to_prisma_schema(&parse_sql(sql).unwrap(), "sqlite");
        let parsed = crate::parse_and_validate(&schema);
        assert!(parsed.is_ok(), "{schema}\n{parsed:?}");
    }
}
