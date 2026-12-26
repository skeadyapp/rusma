//! Semantic validation for parsed Prisma schemas.

use std::collections::{HashMap, HashSet};

use crate::ast::{
    Arity, AttrLevel, Attribute, Expr, Field, Model, Provider, Schema, Span, TypeIndex, is_scalar,
};
use crate::diagnostic::Diagnostic;

pub fn validate(schema: &Schema) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    let index = TypeIndex::build(schema);
    check_datasource(schema, &mut diags);
    let provider = schema.provider();
    check_type_names(schema, &mut diags);
    for model in schema.models() {
        check_model(model, schema, &index, provider, &mut diags);
    }
    for en in schema.enums() {
        check_enum(en, &mut diags);
    }
    check_named_relations(schema, &mut diags);
    check_mapped_names(schema, &mut diags);
    diags
}

fn push(diags: &mut Vec<Diagnostic>, code: &'static str, message: impl Into<String>, span: Span) {
    diags.push(Diagnostic::new(code, message, span.line, span.col));
}

fn check_datasource(schema: &Schema, diags: &mut Vec<Diagnostic>) {
    let datasources: Vec<_> = schema
        .items
        .iter()
        .filter_map(|item| match item {
            crate::ast::Item::Datasource(ds) => Some(ds),
            _ => None,
        })
        .collect();
    if datasources.is_empty() {
        push(
            diags,
            "RUS0100",
            "a schema needs exactly one datasource block",
            Span::default(),
        );
        return;
    }
    if datasources.len() > 1 {
        for ds in datasources.iter().skip(1) {
            push(
                diags,
                "RUS0100",
                "only one datasource block is allowed",
                ds.span,
            );
        }
    }
    let datasource = datasources[0];
    let Some(provider) = datasource.entry("provider") else {
        push(
            diags,
            "RUS0101",
            "datasource is missing `provider`",
            datasource.span,
        );
        return;
    };
    match &provider.value {
        Expr::String(value) => {
            if Provider::parse(value).is_none() {
                push(
                    diags,
                    "RUS0101",
                    format!("unsupported provider `{value}`; use `postgresql` or `sqlite`"),
                    provider.span,
                );
            }
        }
        _ => push(
            diags,
            "RUS0101",
            "`provider` must be a string",
            provider.span,
        ),
    }
    for entry in &datasource.entries {
        match entry.key.as_str() {
            // Prisma 7 deprecates url/directUrl/shadowDatabaseUrl. Accept them
            // for compatibility, but do not use them.
            "provider" | "url" | "directUrl" | "shadowDatabaseUrl" => {}
            "relationMode" => match &entry.value {
                Expr::String(value) if value == "foreignKeys" => {}
                Expr::String(value) if value == "prisma" => push(
                    diags,
                    "RUS0155",
                    "`relationMode = \"prisma\"` is not supported; Rusma uses database foreign keys (use `foreignKeys` or omit relationMode)",
                    entry.span,
                ),
                Expr::String(value) => push(
                    diags,
                    "RUS0155",
                    format!("unsupported relationMode `{value}`; only `foreignKeys` is supported"),
                    entry.span,
                ),
                _ => push(
                    diags,
                    "RUS0155",
                    "`relationMode` must be a string (`foreignKeys`)",
                    entry.span,
                ),
            },
            "extensions" => push(
                diags,
                "RUS0156",
                "`extensions` in datasource is not supported; create PostgreSQL extensions outside Rusma migrations",
                entry.span,
            ),
            other => push(
                diags,
                "RUS0152",
                format!(
                    "unknown datasource key `{other}`; recognized keys are provider, url, directUrl, shadowDatabaseUrl, relationMode, and extensions"
                ),
                entry.span,
            ),
        }
    }
}

fn check_type_names(schema: &Schema, diags: &mut Vec<Diagnostic>) {
    let mut seen: HashMap<&str, Span> = HashMap::new();
    for item in &schema.items {
        let (name, span) = match item {
            crate::ast::Item::Model(model) => (model.name.as_str(), model.span),
            crate::ast::Item::Enum(en) => (en.name.as_str(), en.span),
            crate::ast::Item::View(view) => (view.name.as_str(), view.span),
            crate::ast::Item::Composite(composite) => (composite.name.as_str(), composite.span),
            _ => continue,
        };
        if let Some(previous) = seen.insert(name, span) {
            push(
                diags,
                "RUS0102",
                format!(
                    "type `{name}` is declared more than once (first at {}:{})",
                    previous.line, previous.col
                ),
                span,
            );
        }
    }
}

fn check_model(
    model: &Model,
    schema: &Schema,
    index: &TypeIndex,
    provider: Option<Provider>,
    diags: &mut Vec<Diagnostic>,
) {
    let mut names = HashSet::new();
    for field in &model.fields {
        if !names.insert(field.name.as_str()) {
            push(
                diags,
                "RUS0103",
                format!("field `{}` is declared more than once", field.name),
                field.span,
            );
        }
    }

    for field in &model.fields {
        check_attributes(field, provider, diags);
        check_field_type(field, model, schema, index, provider, diags);
        check_default(field, model, schema, index, diags);
        check_updated_at(field, diags);
        check_field_key_targets(field, index, diags);
        if field.has_attribute("relation") {
            check_relation(field, model, schema, index, diags);
        } else if let Some(target) = schema.model(&field.ty.base) {
            check_unannotated_relation(field, model, target, diags);
        }
    }

    check_primary_keys(model, diags);
    check_unique_criterion(model, index, diags);
}

fn check_primary_keys(model: &Model, diags: &mut Vec<Diagnostic>) {
    let field_ids: Vec<_> = model
        .fields
        .iter()
        .flat_map(|field| {
            field
                .attributes
                .iter()
                .filter(|attribute| attribute.name == "id")
                .map(move |attribute| (field, attribute))
        })
        .collect();
    let block_ids: Vec<_> = model
        .attributes
        .iter()
        .filter(|attribute| attribute.name == "id")
        .collect();
    let total = field_ids.len() + block_ids.len();
    if total <= 1 {
        return;
    }
    for (_, attribute) in field_ids.iter().skip(1) {
        push(
            diags,
            "RUS0144",
            format!(
                "model `{}` declares more than one primary key; use `@id` on one field or a single `@@id`",
                model.name
            ),
            attribute.span,
        );
    }
    let skip_blocks = if field_ids.is_empty() { 1 } else { 0 };
    for attribute in block_ids.iter().skip(skip_blocks) {
        push(
            diags,
            "RUS0144",
            format!(
                "model `{}` declares more than one primary key; use `@id` on one field or a single `@@id`",
                model.name
            ),
            attribute.span,
        );
    }
}

/// Enum fields can carry a key: PostgreSQL stores a native enum type and
/// SQLite stores the labels as TEXT, and both accept a UNIQUE, PRIMARY KEY,
/// or plain index on that column. `is_scalar` stays Prisma-only so the
/// scalar-list and enum-list checks keep their own paths.
fn is_key_capable(field: &Field, index: &TypeIndex) -> bool {
    is_scalar(&field.ty.base) || index.is_enum(&field.ty.base)
}

fn check_field_key_targets(field: &Field, index: &TypeIndex, diags: &mut Vec<Diagnostic>) {
    for attribute in &field.attributes {
        if attribute.name != "id" && attribute.name != "unique" {
            continue;
        }
        if !is_key_capable(field, index) {
            push(
                diags,
                "RUS0145",
                format!(
                    "`@{}` is only valid on scalar fields, not `{}`",
                    attribute.name, field.ty.base
                ),
                attribute.span,
            );
        } else if field.is_list() {
            push(
                diags,
                "RUS0146",
                format!("`@{}` is not allowed on list fields", attribute.name),
                attribute.span,
            );
        }
    }
}

fn check_attributes(field: &Field, provider: Option<Provider>, diags: &mut Vec<Diagnostic>) {
    for attribute in &field.attributes {
        if attribute.level != AttrLevel::Field {
            push(
                diags,
                "RUS0104",
                "block attributes (`@@`) are not allowed on a field",
                attribute.span,
            );
            continue;
        }
        if attribute.name.starts_with("db.") {
            continue;
        }
        if !field_attribute_allowed(&attribute.name) {
            push(
                diags,
                "RUS0105",
                format!("unknown field attribute `@{}`", attribute.name),
                attribute.span,
            );
        }
        if attribute.name == "id" && (field.is_optional() || field.is_list()) {
            push(
                diags,
                "RUS0106",
                "`@id` must be on a required, non-list field",
                attribute.span,
            );
        }
        if attribute.name == "updatedAt" && field.ty.base != "DateTime" {
            push(
                diags,
                "RUS0107",
                "`@updatedAt` is only valid on DateTime fields",
                attribute.span,
            );
        }
        if attribute.name == "map" && attribute.first_string().is_none() {
            push(
                diags,
                "RUS0108",
                "`@map` needs a string argument",
                attribute.span,
            );
        }
        if attribute.name == "ignore" {
            push(
                diags,
                "RUS0140",
                "`@ignore` is not supported; remove the field or model it explicitly",
                attribute.span,
            );
        }
        match attribute.name.as_str() {
            "id" | "unique" => {
                if !attribute.args.is_empty() {
                    push(
                        diags,
                        "RUS0154",
                        format!("arguments on `@{}` are not supported yet", attribute.name),
                        attribute.span,
                    );
                }
            }
            "map" => {
                if attribute.first_string().is_none() {
                    push(
                        diags,
                        "RUS0108",
                        "`@map` needs a string argument",
                        attribute.span,
                    );
                } else if attribute.args.len() != 1 || attribute.args[0].name.is_some() {
                    push(
                        diags,
                        "RUS0154",
                        "`@map` takes exactly one positional string argument",
                        attribute.span,
                    );
                }
            }
            "default" => {
                if attribute.args.len() != 1 || attribute.args[0].name.is_some() {
                    push(
                        diags,
                        "RUS0154",
                        "`@default` takes exactly one positional value",
                        attribute.span,
                    );
                }
            }
            "updatedAt" if !attribute.args.is_empty() => {
                push(
                    diags,
                    "RUS0154",
                    "`@updatedAt` does not take arguments",
                    attribute.span,
                );
            }
            _ => {}
        }
    }
    for attribute in &field.attributes {
        if let Some(native) = attribute.name.strip_prefix("db.") {
            check_native_type(field, native, attribute, provider, diags);
        }
    }
}

fn field_attribute_allowed(name: &str) -> bool {
    matches!(
        name,
        "id" | "default" | "unique" | "relation" | "map" | "updatedAt" | "ignore"
    )
}

fn check_native_type(
    field: &Field,
    native: &str,
    attribute: &Attribute,
    provider: Option<Provider>,
    diags: &mut Vec<Diagnostic>,
) {
    let is_pg = !matches!(provider, Some(Provider::Sqlite));
    let known = if is_pg {
        matches!(
            native,
            "Text"
                | "Char"
                | "VarChar"
                | "Bit"
                | "VarBit"
                | "Uuid"
                | "Xml"
                | "Inet"
                | "Citext"
                | "Boolean"
                | "Integer"
                | "SmallInt"
                | "BigInt"
                | "Real"
                | "DoublePrecision"
                | "Decimal"
                | "Money"
                | "Timestamp"
                | "Timestamptz"
                | "Date"
                | "Time"
                | "Timetz"
                | "Json"
                | "JsonB"
                | "ByteA"
                | "Oid"
                | "Cidr"
                | "MacAddr"
                | "Int2"
                | "Int4"
                | "Int8"
                | "Float4"
                | "Float8"
                | "Numeric"
        )
    } else {
        matches!(
            native,
            "Text"
                | "Integer"
                | "Real"
                | "Blob"
                | "Boolean"
                | "DateTime"
                | "Decimal"
                | "Json"
                | "Uuid"
                | "Bytes"
                | "Int"
                | "BigInt"
                | "Float"
                | "Double"
                | "String"
        )
    };
    if !known {
        push(
            diags,
            "RUS0109",
            format!("unknown native type `@db.{native}`"),
            attribute.span,
        );
    }
    if native == "Uuid" && field.ty.base != "String" && field.ty.base != "Uuid" {
        push(
            diags,
            "RUS0110",
            "`@db.Uuid` is only valid on String or Uuid fields",
            attribute.span,
        );
    }
    if is_pg && matches!(native, "Date" | "Time" | "Timetz") && field.ty.base != "DateTime" {
        push(
            diags,
            "RUS0110",
            format!("`@db.{native}` is only valid on DateTime fields"),
            attribute.span,
        );
    }
    if is_pg && native == "Timetz" {
        push(
            diags,
            "RUS0143",
            "PostgreSQL `@db.Timetz` is not supported yet; use `@db.Time`",
            attribute.span,
        );
    }
}

fn check_field_type(
    field: &Field,
    model: &Model,
    schema: &Schema,
    index: &TypeIndex,
    provider: Option<Provider>,
    diags: &mut Vec<Diagnostic>,
) {
    if field.ty.unsupported {
        return;
    }
    if is_scalar(&field.ty.base) {
        if provider == Some(Provider::Sqlite) && field.is_list() {
            push(
                diags,
                "RUS0111",
                "SQLite does not support scalar lists",
                field.span,
            );
        }
        if field.ty.base == "Json" && field.is_list() && provider == Some(Provider::Sqlite) {
            push(
                diags,
                "RUS0111",
                "SQLite does not support Json lists",
                field.span,
            );
        }
        return;
    }
    if index.is_enum(&field.ty.base) {
        if field.is_list() {
            push(
                diags,
                "RUS0112",
                "enum lists are not supported; use a scalar enum field",
                field.span,
            );
        }
        return;
    }
    if index.is_model(&field.ty.base) {
        return;
    }
    if index.is_composite(&field.ty.base) || index.views.contains_key(&field.ty.base) {
        push(
            diags,
            "RUS0113",
            format!(
                "type `{}` is not supported as a field type by Rusma",
                field.ty.base
            ),
            field.span,
        );
        return;
    }
    let _ = (model, schema);
    push(
        diags,
        "RUS0114",
        format!("unknown field type `{}`", field.ty.base),
        field.span,
    );
}

fn check_default(
    field: &Field,
    model: &Model,
    schema: &Schema,
    index: &TypeIndex,
    diags: &mut Vec<Diagnostic>,
) {
    let Some(attribute) = field.attribute("default") else {
        return;
    };
    if field.is_list() {
        push(
            diags,
            "RUS0115",
            "`@default` is not allowed on list fields",
            attribute.span,
        );
        return;
    }
    let Some(value) = attribute.args.first().map(|arg| &arg.value) else {
        push(diags, "RUS0115", "`@default` needs a value", attribute.span);
        return;
    };
    if index.is_model(&field.ty.base) {
        push(
            diags,
            "RUS0116",
            "`@default` is not allowed on relation fields",
            attribute.span,
        );
        return;
    }
    let ok = if let Expr::Func(name, args) = value {
        match name.as_str() {
            "autoincrement" => {
                matches!(field.ty.base.as_str(), "Int" | "BigInt")
                    && field.has_attribute("id")
                    && model.id_fields().len() == 1
                    && !model
                        .attributes
                        .iter()
                        .any(|attribute| attribute.name == "id")
                    && !field.is_list()
            }
            "now" => field.ty.base == "DateTime",
            "uuid" => {
                (field.ty.base == "String" || field.ty.base == "Uuid")
                    && (args.is_empty()
                        || matches!(args.as_slice(), [Expr::Number(value)] if value == "4" || value == "7"))
            }
            "cuid" => {
                field.ty.base == "String"
                    && !field
                        .attributes
                        .iter()
                        .any(|attribute| attribute.name == "db.Uuid")
                    && (args.is_empty()
                        || matches!(args.as_slice(), [Expr::Number(value)] if value == "2"))
            }
            "nanoid" => {
                field.ty.base == "String"
                    && !field
                        .attributes
                        .iter()
                        .any(|attribute| attribute.name == "db.Uuid")
                    && (args.is_empty() || matches!(args.as_slice(), [Expr::Number(_)]))
            }
            "dbgenerated" => true,
            _ => false,
        }
    } else {
        match field.ty.base.as_str() {
            "String" => matches!(value, Expr::String(_)),
            "Boolean" => matches!(value, Expr::Bool(_)),
            "Int" | "BigInt" | "Float" | "Decimal" => matches!(value, Expr::Number(_)),
            "DateTime" => matches!(value, Expr::String(_)),
            "Json" => matches!(value, Expr::String(_)),
            "Bytes" => matches!(value, Expr::String(_)),
            other => {
                if let Some(en) = schema.enum_def(other) {
                    match value {
                        Expr::Ident(value) => en
                            .variants
                            .iter()
                            .any(|variant| variant.name == *value || variant.db_name() == value),
                        _ => false,
                    }
                } else {
                    false
                }
            }
        }
    };
    if !ok {
        push(
            diags,
            "RUS0117",
            format!(
                "default value does not match field type `{}`",
                field.ty.base
            ),
            attribute.span,
        );
    }
    let _ = model;
}

fn check_updated_at(field: &Field, diags: &mut Vec<Diagnostic>) {
    if field.has_attribute("updatedAt") && field.is_list() {
        push(
            diags,
            "RUS0107",
            "`@updatedAt` is not allowed on list fields",
            field.span,
        );
    }
}

fn check_relation(
    field: &Field,
    model: &Model,
    schema: &Schema,
    index: &TypeIndex,
    diags: &mut Vec<Diagnostic>,
) {
    let attribute = field.attribute("relation").unwrap();
    check_relation_arguments(attribute, diags);
    let Some(target) = schema.model(&field.ty.base) else {
        push(
            diags,
            "RUS0118",
            format!(
                "`@relation` is only valid on model fields, not `{}`",
                field.ty.base
            ),
            field.span,
        );
        return;
    };
    let fields = relation_field_names(attribute, "fields");
    let references = relation_field_names(attribute, "references");
    let has_fields = fields.is_some();
    if fields.is_some() != references.is_some() {
        push(
            diags,
            "RUS0119",
            "`fields` and `references` must be used together",
            attribute.span,
        );
        return;
    }
    if field.is_list() && fields.is_some() {
        push(
            diags,
            "RUS0120",
            "a list relation cannot define `fields`",
            attribute.span,
        );
    }
    if let (Some(fields), Some(references)) = (fields, references) {
        if fields.len() != references.len() {
            push(
                diags,
                "RUS0121",
                "`fields` and `references` must have the same length",
                attribute.span,
            );
        }
        for (left, right) in fields.iter().zip(references.iter()) {
            let Some(local) = model.field(left) else {
                push(
                    diags,
                    "RUS0122",
                    format!(
                        "relation scalar `{left}` does not exist on `{}`",
                        model.name
                    ),
                    attribute.span,
                );
                continue;
            };
            if index.is_model(&local.ty.base) || index.is_enum(&local.ty.base) {
                push(
                    diags,
                    "RUS0123",
                    format!("relation scalar `{left}` must be a scalar field"),
                    local.span,
                );
            }
            if local.is_optional() != field.is_optional() {
                push(
                    diags,
                    "RUS0129",
                    format!(
                        "relation `{}.{}` and scalar `{left}` must both be optional or both required",
                        model.name, field.name
                    ),
                    attribute.span,
                );
            }
            let Some(remote) = target.field(right) else {
                push(
                    diags,
                    "RUS0124",
                    format!(
                        "referenced field `{right}` does not exist on `{}`",
                        target.name
                    ),
                    attribute.span,
                );
                continue;
            };
            if local.ty.base != remote.ty.base {
                push(
                    diags,
                    "RUS0125",
                    format!(
                        "relation field type mismatch: `{left}` is `{}` but `{}` is `{}`",
                        local.ty.base, right, remote.ty.base
                    ),
                    attribute.span,
                );
            }
        }
        let unique = target.unique_criteria().into_iter().any(|criterion| {
            criterion.len() == references.len()
                && criterion
                    .iter()
                    .zip(references.iter())
                    .all(|(field, name)| field.name == *name)
        });
        if !unique {
            push(
                diags,
                "RUS0126",
                format!(
                    "referenced fields on `{}` must form a unique criterion",
                    target.name
                ),
                attribute.span,
            );
        }
    }
    for action in ["onDelete", "onUpdate"] {
        if let Some(value) = attribute.arg_value(action) {
            let valid = match value {
                Expr::Ident(value) => matches!(
                    value.as_str(),
                    "Cascade" | "Restrict" | "NoAction" | "SetNull" | "SetDefault"
                ),
                _ => false,
            };
            if !valid {
                push(
                    diags,
                    "RUS0127",
                    format!("invalid `{action}` referential action"),
                    attribute.span,
                );
            }
        }
    }
    if !target.fields.is_empty() && !field.is_list() && !has_fields {
        // The virtual side of a relation is allowed, but it must have a
        // matching relation field on the other model. A full bidirectional
        // check is intentionally left to `rusma check` warnings later.
    }
}

fn check_relation_arguments(attribute: &Attribute, diags: &mut Vec<Diagnostic>) {
    let mut positional = 0;
    let mut name_args = 0;
    for arg in &attribute.args {
        match &arg.name {
            None => {
                positional += 1;
                if positional > 1 || !matches!(arg.value, Expr::String(_)) {
                    push(
                        diags,
                        "RUS0154",
                        "`@relation` accepts at most one positional string name",
                        attribute.span,
                    );
                } else {
                    name_args += 1;
                }
            }
            Some(key) => match key.as_str() {
                "name" => {
                    name_args += 1;
                    if !matches!(arg.value, Expr::String(_)) {
                        push(
                            diags,
                            "RUS0154",
                            "`@relation(name: ...)` expects a string",
                            attribute.span,
                        );
                    }
                }
                "fields" | "references" => {
                    let valid = matches!(
                        &arg.value,
                        Expr::Array(items)
                            if !items.is_empty()
                                && items.iter().all(|item| matches!(item, Expr::Ident(_)))
                    );
                    if !valid {
                        push(
                            diags,
                            "RUS0154",
                            format!("`{key}` must be a non-empty array of field names"),
                            attribute.span,
                        );
                    }
                }
                "onDelete" | "onUpdate" => {
                    if !matches!(arg.value, Expr::Ident(_)) {
                        push(
                            diags,
                            "RUS0154",
                            format!("`{key}` expects a referential action"),
                            attribute.span,
                        );
                    }
                }
                other => push(
                    diags,
                    "RUS0154",
                    format!("unknown `@relation` argument `{other}`"),
                    attribute.span,
                ),
            },
        }
    }
    if name_args > 1 {
        push(
            diags,
            "RUS0154",
            "`@relation` can declare its name only once",
            attribute.span,
        );
    }
}

fn check_unannotated_relation(
    field: &Field,
    model: &Model,
    target: &Model,
    diags: &mut Vec<Diagnostic>,
) {
    if field.is_list() {
        return;
    }
    if field.is_optional() {
        return;
    }
    if target.fields.is_empty() {
        push(
            diags,
            "RUS0128",
            format!(
                "relation field `{}.{}` has no `@relation` attribute",
                model.name, field.name
            ),
            field.span,
        );
    }
}

fn relation_field_names(attribute: &Attribute, name: &str) -> Option<Vec<String>> {
    match attribute.arg_value(name) {
        Some(Expr::Array(items)) => Some(
            items
                .iter()
                .filter_map(|item| match item {
                    Expr::Ident(value) => Some(value.clone()),
                    _ => None,
                })
                .collect(),
        ),
        _ => None,
    }
}

fn check_unique_criterion(model: &Model, index: &TypeIndex, diags: &mut Vec<Diagnostic>) {
    if model.unique_criteria().is_empty() {
        push(
            diags,
            "RUS0129",
            format!(
                "model `{}` needs a unique criterion (`@id`, `@@id`, `@unique`, or `@@unique`)",
                model.name
            ),
            model.span,
        );
    }
    let mut criteria: Vec<(Vec<String>, Span)> = Vec::new();
    for field in &model.fields {
        if field.has_attribute("id") || field.has_attribute("unique") {
            record_criterion(
                &mut criteria,
                vec![field.name.clone()],
                field.span,
                model,
                diags,
            );
        }
    }
    let mut explicit_names: HashMap<String, Span> = HashMap::new();
    for attribute in &model.attributes {
        if attribute.level != AttrLevel::Block {
            push(
                diags,
                "RUS0130",
                "field attributes (`@`) are not allowed on a model block",
                attribute.span,
            );
            continue;
        }
        match attribute.name.as_str() {
            "schema" | "fulltext" => {
                push(
                    diags,
                    "RUS0153",
                    format!("`@@{}` is not supported by Rusma", attribute.name),
                    attribute.span,
                );
            }
            "ignore" => push(
                diags,
                "RUS0141",
                "`@@ignore` is not supported; remove the model or model it explicitly",
                attribute.span,
            ),
            "map" => {
                if attribute.first_string().is_none() {
                    push(
                        diags,
                        "RUS0108",
                        "`@@map` needs a string argument",
                        attribute.span,
                    );
                } else if attribute.args.len() != 1 || attribute.args[0].name.is_some() {
                    push(
                        diags,
                        "RUS0154",
                        "`@@map` takes exactly one positional string argument",
                        attribute.span,
                    );
                }
            }
            "id" | "unique" | "index" => {
                let fields = check_key_block(model, attribute, index, diags);
                if matches!(attribute.name.as_str(), "id" | "unique") {
                    if let Some(fields) = fields {
                        record_criterion(&mut criteria, fields, attribute.span, model, diags);
                    }
                    if let Some(Expr::String(name)) = attribute.arg_value("name")
                        && explicit_names
                            .insert(name.clone(), attribute.span)
                            .is_some()
                    {
                        push(
                            diags,
                            "RUS0151",
                            format!(
                                "constraint name `{name}` is used more than once on `{}`",
                                model.name
                            ),
                            attribute.span,
                        );
                    }
                }
            }
            _ => push(
                diags,
                "RUS0131",
                format!("unknown model attribute `@@{}`", attribute.name),
                attribute.span,
            ),
        }
    }
}

fn record_criterion(
    seen: &mut Vec<(Vec<String>, Span)>,
    fields: Vec<String>,
    span: Span,
    model: &Model,
    diags: &mut Vec<Diagnostic>,
) {
    if let Some((_, first)) = seen.iter().find(|(existing, _)| *existing == fields) {
        push(
            diags,
            "RUS0150",
            format!(
                "unique criterion on `{}` ({}) is declared more than once (first at {}:{})",
                model.name,
                fields.join(", "),
                first.line,
                first.col
            ),
            span,
        );
    } else {
        seen.push((fields, span));
    }
}

fn check_key_block(
    model: &Model,
    attribute: &Attribute,
    index: &TypeIndex,
    diags: &mut Vec<Diagnostic>,
) -> Option<Vec<String>> {
    let kind = attribute.name.as_str();
    let mut field_args = 0;
    for arg in &attribute.args {
        match &arg.name {
            None => {
                field_args += 1;
                if field_args > 1 {
                    push(
                        diags,
                        "RUS0154",
                        format!("`@@{kind}` accepts only one `fields` array"),
                        attribute.span,
                    );
                }
            }
            Some(key) => match key.as_str() {
                "fields" => {
                    field_args += 1;
                    if field_args > 1 {
                        push(
                            diags,
                            "RUS0154",
                            format!("`@@{kind}` accepts only one `fields` array"),
                            attribute.span,
                        );
                    }
                }
                "name" if kind != "index" => {
                    if !matches!(arg.value, Expr::String(_)) {
                        push(
                            diags,
                            "RUS0154",
                            format!("`name` on `@@{kind}` must be a string"),
                            attribute.span,
                        );
                    }
                }
                "map" => {
                    if !matches!(arg.value, Expr::String(_)) {
                        push(
                            diags,
                            "RUS0154",
                            format!("`map` on `@@{kind}` must be a string"),
                            attribute.span,
                        );
                    }
                }
                "type" | "ops" if kind == "index" => push(
                    diags,
                    "RUS0154",
                    format!("`{key}` on `@@index` is not supported yet"),
                    attribute.span,
                ),
                other => push(
                    diags,
                    "RUS0154",
                    format!("unknown argument `{other}` on `@@{kind}`"),
                    attribute.span,
                ),
            },
        }
    }
    let Some(Expr::Array(items)) = attribute.fields_arg() else {
        push(
            diags,
            "RUS0132",
            format!("`@@{kind}` needs a `fields` array"),
            attribute.span,
        );
        return None;
    };
    if items.is_empty() {
        push(
            diags,
            "RUS0148",
            format!("`@@{kind}` needs at least one field"),
            attribute.span,
        );
        return None;
    }
    let mut names = Vec::new();
    let mut seen_fields: HashSet<String> = HashSet::new();
    for item in items {
        let field_name = match item {
            Expr::Ident(name) => name.as_str(),
            Expr::Func(name, args) if kind == "index" => {
                check_index_field_modifiers(args, attribute, diags);
                name.as_str()
            }
            Expr::Func(_, _) => {
                push(
                    diags,
                    "RUS0154",
                    format!("field modifiers on `@@{kind}` are not supported yet"),
                    attribute.span,
                );
                continue;
            }
            _ => {
                push(
                    diags,
                    "RUS0132",
                    "`fields` must contain field names",
                    attribute.span,
                );
                continue;
            }
        };
        if !seen_fields.insert(field_name.to_string()) {
            push(
                diags,
                "RUS0149",
                format!("field `{field_name}` is listed more than once in `@@{kind}`"),
                attribute.span,
            );
        }
        let Some(field) = model.field(field_name) else {
            push(
                diags,
                "RUS0133",
                format!("field `{field_name}` does not exist on `{}`", model.name),
                attribute.span,
            );
            continue;
        };
        if !is_key_capable(field, index) {
            push(
                diags,
                "RUS0145",
                format!("`@@{kind}` field `{field_name}` must be a scalar field"),
                attribute.span,
            );
        } else if field.is_list() {
            push(
                diags,
                "RUS0146",
                format!("`@@{kind}` field `{field_name}` cannot be a list"),
                attribute.span,
            );
        } else if kind == "id" && field.is_optional() {
            push(
                diags,
                "RUS0147",
                format!("`@@id` field `{field_name}` must be required"),
                attribute.span,
            );
        }
        names.push(field_name.to_string());
    }
    if names.is_empty() { None } else { Some(names) }
}

fn check_index_field_modifiers(args: &[Expr], attribute: &Attribute, diags: &mut Vec<Diagnostic>) {
    for arg in args {
        match arg {
            Expr::Named(key, value) if key == "sort" => {
                let valid = matches!(
                    &**value,
                    Expr::Ident(direction)
                        if direction.eq_ignore_ascii_case("asc")
                            || direction.eq_ignore_ascii_case("desc")
                );
                if !valid {
                    push(
                        diags,
                        "RUS0154",
                        "`sort` on an `@@index` field expects Asc or Desc",
                        attribute.span,
                    );
                }
            }
            Expr::Named(key, _) => push(
                diags,
                "RUS0154",
                format!("`{key}` on an `@@index` field is not supported yet"),
                attribute.span,
            ),
            _ => push(
                diags,
                "RUS0154",
                "`@@index` field modifiers only support `sort`",
                attribute.span,
            ),
        }
    }
}

fn check_enum(en: &crate::ast::EnumDef, diags: &mut Vec<Diagnostic>) {
    if en.variants.is_empty() {
        push(
            diags,
            "RUS0134",
            format!("enum `{}` must have at least one value", en.name),
            en.span,
        );
    }
    let mut seen = HashSet::new();
    let mut db_seen = HashSet::new();
    for variant in &en.variants {
        if !seen.insert(variant.name.as_str()) {
            push(
                diags,
                "RUS0135",
                format!("enum value `{}` is declared more than once", variant.name),
                variant.span,
            );
        }
        if !db_seen.insert(variant.db_name()) {
            push(
                diags,
                "RUS0135",
                format!(
                    "enum value `{}` maps to database value `{}`, which is already used",
                    variant.name,
                    variant.db_name()
                ),
                variant.span,
            );
        }
        for attribute in &variant.attributes {
            if attribute.name != "map" {
                push(
                    diags,
                    "RUS0136",
                    format!("unknown enum value attribute `@{}`", attribute.name),
                    attribute.span,
                );
            } else if attribute.first_string().is_none() {
                push(
                    diags,
                    "RUS0108",
                    "`@map` needs a string argument",
                    attribute.span,
                );
            } else if attribute.args.len() != 1 || attribute.args[0].name.is_some() {
                push(
                    diags,
                    "RUS0154",
                    "`@map` takes exactly one positional string argument",
                    attribute.span,
                );
            }
        }
    }
    for attribute in &en.attributes {
        match attribute.name.as_str() {
            "map" => {
                if attribute.first_string().is_none() {
                    push(
                        diags,
                        "RUS0108",
                        "`@@map` needs a string argument",
                        attribute.span,
                    );
                } else if attribute.args.len() != 1 || attribute.args[0].name.is_some() {
                    push(
                        diags,
                        "RUS0154",
                        "`@@map` takes exactly one positional string argument",
                        attribute.span,
                    );
                }
            }
            "schema" => push(
                diags,
                "RUS0153",
                "`@@schema` is not supported by Rusma",
                attribute.span,
            ),
            _ => push(
                diags,
                "RUS0137",
                format!("unknown enum attribute `@@{}`", attribute.name),
                attribute.span,
            ),
        }
    }
}

fn check_named_relations(schema: &Schema, diags: &mut Vec<Diagnostic>) {
    struct Side {
        model: String,
        field: String,
        target: String,
        name: Option<String>,
        owning: bool,
        list: bool,
        span: Span,
    }

    let mut groups: HashMap<(String, String), Vec<Side>> = HashMap::new();
    for model in schema.models() {
        for field in &model.fields {
            if schema.model(&field.ty.base).is_none() {
                continue;
            }
            let attribute = field.attribute("relation");
            let name = attribute
                .and_then(|attribute| attribute.relation_name())
                .map(str::to_string);
            let owning = attribute.is_some_and(|attribute| {
                let fields = relation_field_names(attribute, "fields");
                let references = relation_field_names(attribute, "references");
                matches!((fields, references), (Some(fields), Some(references))
                    if !fields.is_empty() && fields.len() == references.len())
            });
            let mut pair = [model.name.clone(), field.ty.base.clone()];
            pair.sort();
            groups
                .entry((pair[0].clone(), pair[1].clone()))
                .or_default()
                .push(Side {
                    model: model.name.clone(),
                    field: field.name.clone(),
                    target: field.ty.base.clone(),
                    name,
                    owning,
                    list: field.is_list(),
                    span: field.span,
                });
        }
    }

    for ((left, right), sides) in groups {
        let mut inverse_names: HashMap<(&str, Option<&str>), &str> = HashMap::new();
        for side in &sides {
            if side.owning {
                continue;
            }
            if let Some(previous) =
                inverse_names.insert((side.model.as_str(), side.name.as_deref()), &side.field)
            {
                let relation_name = side
                    .name
                    .as_deref()
                    .map(|name| format!("name `{name}`"))
                    .unwrap_or_else(|| "an unnamed relation".to_string());
                push(
                    diags,
                    "RUS0142",
                    format!(
                        "relation `{}.{}` has {relation_name}, already used by inverse field `{}.{previous}` between `{left}` and `{right}`",
                        side.model, side.field, side.model
                    ),
                    side.span,
                );
            }
        }
        let owning_count = sides.iter().filter(|side| side.owning).count();
        if owning_count == 0 {
            let implicit_many_to_many = sides.len() > 1 && sides.iter().all(|side| side.list);
            for side in &sides {
                if implicit_many_to_many {
                    push(
                        diags,
                        "RUS0157",
                        format!(
                            "implicit many-to-many relation between `{left}` and `{right}` is not supported; add an explicit join model with `@relation(fields: ..., references: ...)`"
                        ),
                        side.span,
                    );
                } else {
                    push(
                        diags,
                        "RUS0142",
                        format!(
                            "relation `{}.{}` has no owning `@relation(fields: ..., references: ...)` between `{left}` and `{right}`",
                            side.model, side.field
                        ),
                        side.span,
                    );
                }
            }
            continue;
        }
        if owning_count > 1 {
            for side in &sides {
                if side.name.is_none() {
                    push(
                        diags,
                        "RUS0142",
                        format!(
                            "relation `{}.{}` is ambiguous: name every @relation between `{left}` and `{right}`",
                            side.model, side.field
                        ),
                        side.span,
                    );
                }
            }
        }
        let mut owning_names: HashSet<&str> = HashSet::new();
        for side in sides.iter().filter(|side| side.owning) {
            if let Some(name) = side.name.as_deref()
                && !owning_names.insert(name)
            {
                push(
                    diags,
                    "RUS0142",
                    format!(
                        "relation name `{name}` is used more than once on the owning side between `{left}` and `{right}`"
                    ),
                    side.span,
                );
            }
        }
        // Every owning side needs at least one matching inverse field, and
        // every inverse field needs a matching owning side. This catches both
        // one-sided relations and mismatched `@relation("Name")` spellings.
        for side in sides.iter().filter(|side| side.owning) {
            let matched = sides.iter().any(|other| {
                !other.owning
                    && other.name == side.name
                    && other.model == side.target
                    && other.target == side.model
            });
            if !matched {
                push(
                    diags,
                    "RUS0142",
                    format!(
                        "relation `{}.{}` has no matching opposite field on `{}` between `{left}` and `{right}`",
                        side.model, side.field, side.target
                    ),
                    side.span,
                );
            }
        }
        for side in sides.iter().filter(|side| !side.owning) {
            let matched = sides.iter().any(|other| {
                other.owning
                    && other.name == side.name
                    && side.model == other.target
                    && side.target == other.model
            });
            if !matched {
                let message = match side.name.as_deref() {
                    Some(name) => format!(
                        "relation `{}.{}` names `{name}` but no owning @relation between `{left}` and `{right}` uses that name",
                        side.model, side.field
                    ),
                    None => format!(
                        "relation `{}.{}` has no matching owning `@relation` between `{left}` and `{right}`",
                        side.model, side.field
                    ),
                };
                push(diags, "RUS0142", message, side.span);
            }
        }
    }
}

fn check_mapped_names(schema: &Schema, diags: &mut Vec<Diagnostic>) {
    let mut models: HashMap<&str, Span> = HashMap::new();
    let mut table_names: HashMap<&str, Span> = HashMap::new();
    for model in schema.models() {
        if let Some(previous) = models.insert(model.db_name(), model.span) {
            push(
                diags,
                "RUS0138",
                format!(
                    "database table name `{}` is used more than once (first at {}:{})",
                    model.db_name(),
                    previous.line,
                    previous.col
                ),
                model.span,
            );
        }
        table_names.insert(model.db_name(), model.span);
        let mut fields: HashMap<&str, Span> = HashMap::new();
        for field in &model.fields {
            if let Some(previous) = fields.insert(field.db_name(), field.span) {
                push(
                    diags,
                    "RUS0139",
                    format!(
                        "database column name `{}` is used more than once on `{}` (first at {}:{})",
                        field.db_name(),
                        model.name,
                        previous.line,
                        previous.col
                    ),
                    field.span,
                );
            }
        }
    }
    for en in schema.enums() {
        if let Some(previous) = table_names.insert(en.db_name(), en.span) {
            push(
                diags,
                "RUS0138",
                format!(
                    "database type name `{}` is already used by another type (first at {}:{})",
                    en.db_name(),
                    previous.line,
                    previous.col
                ),
                en.span,
            );
        }
    }
}

/// Returns true when `arity` describes a list.
pub fn is_list_arity(arity: Arity) -> bool {
    matches!(arity, Arity::List | Arity::OptionalList)
}
