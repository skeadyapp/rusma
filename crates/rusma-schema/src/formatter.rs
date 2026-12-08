//! Canonical formatter for the Prisma schema language.

use crate::ast::{
    Arity, AttrLevel, Attribute, Comment, CompositeType, ConfigEntry, Datasource, EnumDef,
    EnumVariant, Expr, Field, Generator, Item, Model, Schema, View,
};

pub fn format(schema: &Schema) -> String {
    let mut out = String::new();
    for (index, item) in schema.items.iter().enumerate() {
        if index > 0 {
            out.push('\n');
        }
        match item {
            Item::Datasource(datasource) => format_datasource(&mut out, datasource),
            Item::Generator(generator) => format_generator(&mut out, generator),
            Item::Model(model) => format_model(&mut out, model),
            Item::Enum(en) => format_enum(&mut out, en),
            Item::View(view) => format_view(&mut out, view),
            Item::Composite(composite) => format_composite(&mut out, composite),
        }
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    emit_comments(&mut out, 0, &schema.trailing, false);
    out
}

fn format_datasource(out: &mut String, datasource: &Datasource) {
    emit_comments(out, 0, &datasource.leading, false);
    out.push_str("datasource ");
    out.push_str(&datasource.name);
    out.push_str(" {\n");
    format_config_entries(out, &datasource.entries);
    emit_comments(out, 2, &datasource.inner_trailing, false);
    out.push('}');
    emit_trailing(out, &datasource.trailing);
    out.push('\n');
}

fn format_generator(out: &mut String, generator: &Generator) {
    emit_comments(out, 0, &generator.leading, false);
    out.push_str("generator ");
    out.push_str(&generator.name);
    out.push_str(" {\n");
    format_config_entries(out, &generator.entries);
    emit_comments(out, 2, &generator.inner_trailing, false);
    out.push('}');
    emit_trailing(out, &generator.trailing);
    out.push('\n');
}

fn format_config_entries(out: &mut String, entries: &[ConfigEntry]) {
    let width = entries
        .iter()
        .map(|entry| entry.key.chars().count())
        .max()
        .unwrap_or(0);
    for entry in entries {
        emit_comments(out, 2, &entry.leading, false);
        out.push_str("  ");
        out.push_str(&format!("{:width$}", entry.key, width = width));
        out.push_str(" = ");
        out.push_str(&format_expr(&entry.value));
        emit_trailing(out, &entry.trailing);
        out.push('\n');
    }
}

fn format_model(out: &mut String, model: &Model) {
    emit_comments(out, 0, &model.leading, false);
    out.push_str("model ");
    out.push_str(&model.name);
    out.push_str(" {\n");
    format_fields(out, &model.fields);
    format_block_attributes(out, &model.attributes, !model.fields.is_empty());
    emit_comments(out, 2, &model.inner_trailing, false);
    out.push('}');
    emit_trailing(out, &model.trailing);
    out.push('\n');
}

fn format_view(out: &mut String, view: &View) {
    emit_comments(out, 0, &view.leading, false);
    out.push_str("view ");
    out.push_str(&view.name);
    out.push_str(" {\n");
    format_fields(out, &view.fields);
    format_block_attributes(out, &view.attributes, !view.fields.is_empty());
    emit_comments(out, 2, &view.inner_trailing, false);
    out.push('}');
    emit_trailing(out, &view.trailing);
    out.push('\n');
}

fn format_composite(out: &mut String, composite: &CompositeType) {
    emit_comments(out, 0, &composite.leading, false);
    out.push_str("type ");
    out.push_str(&composite.name);
    out.push_str(" {\n");
    format_fields(out, &composite.fields);
    format_block_attributes(out, &composite.attributes, !composite.fields.is_empty());
    emit_comments(out, 2, &composite.inner_trailing, false);
    out.push('}');
    emit_trailing(out, &composite.trailing);
    out.push('\n');
}

fn format_fields(out: &mut String, fields: &[Field]) {
    let name_width = fields
        .iter()
        .map(|field| field.name.chars().count())
        .max()
        .unwrap_or(0);
    let type_width = fields
        .iter()
        .map(|field| format_field_type(&field.ty).chars().count())
        .max()
        .unwrap_or(0);
    for field in fields {
        emit_comments(out, 2, &field.leading, false);
        for attribute in &field.attributes {
            emit_comments(out, 2, &attribute.leading, false);
        }
        out.push_str("  ");
        out.push_str(&format!("{:width$}", field.name, width = name_width));
        out.push(' ');
        out.push_str(&format!(
            "{:width$}",
            format_field_type(&field.ty),
            width = type_width
        ));
        if !field.attributes.is_empty() {
            out.push(' ');
            let attributes: Vec<String> = field.attributes.iter().map(format_attribute).collect();
            out.push_str(&attributes.join(" "));
        }
        while out.ends_with(' ') {
            out.pop();
        }
        emit_trailing(out, &field.trailing);
        out.push('\n');
    }
}

fn format_block_attributes(out: &mut String, attributes: &[Attribute], needs_blank: bool) {
    if attributes.is_empty() {
        return;
    }
    if needs_blank {
        out.push('\n');
    }
    for attribute in attributes {
        emit_comments(out, 2, &attribute.leading, false);
        out.push_str("  ");
        out.push_str(&format_attribute(attribute));
        emit_trailing(out, &attribute.trailing);
        out.push('\n');
    }
}

fn format_enum(out: &mut String, en: &EnumDef) {
    emit_comments(out, 0, &en.leading, false);
    out.push_str("enum ");
    out.push_str(&en.name);
    out.push_str(" {\n");
    for variant in &en.variants {
        format_enum_variant(out, variant);
    }
    format_block_attributes(out, &en.attributes, !en.variants.is_empty());
    emit_comments(out, 2, &en.inner_trailing, false);
    out.push('}');
    emit_trailing(out, &en.trailing);
    out.push('\n');
}

fn format_enum_variant(out: &mut String, variant: &EnumVariant) {
    emit_comments(out, 2, &variant.leading, false);
    for attribute in &variant.attributes {
        emit_comments(out, 2, &attribute.leading, false);
    }
    out.push_str("  ");
    out.push_str(&variant.name);
    if !variant.attributes.is_empty() {
        out.push(' ');
        let attributes: Vec<String> = variant.attributes.iter().map(format_attribute).collect();
        out.push_str(&attributes.join(" "));
    }
    emit_trailing(out, &variant.trailing);
    out.push('\n');
}

fn format_field_type(ty: &crate::ast::FieldType) -> String {
    let base = if ty.unsupported {
        format!("Unsupported({})", quote_string(&ty.base))
    } else {
        ty.base.clone()
    };
    match ty.arity {
        Arity::Required => base,
        Arity::Optional => format!("{base}?"),
        Arity::List => format!("{base}[]"),
        Arity::OptionalList => format!("{base}[]?"),
    }
}

fn format_attribute(attribute: &Attribute) -> String {
    let mut out = String::new();
    out.push_str(match attribute.level {
        AttrLevel::Field => "@",
        AttrLevel::Block => "@@",
    });
    out.push_str(&attribute.name);
    if !attribute.args.is_empty() {
        out.push('(');
        let args: Vec<String> = attribute
            .args
            .iter()
            .map(|arg| match &arg.name {
                Some(name) => format!("{name}: {}", format_expr(&arg.value)),
                None => format_expr(&arg.value),
            })
            .collect();
        out.push_str(&args.join(", "));
        out.push(')');
    }
    out
}

pub fn format_expr(expr: &Expr) -> String {
    match expr {
        Expr::String(value) => quote_string(value),
        Expr::Number(value) => value.clone(),
        Expr::Bool(value) => value.to_string(),
        Expr::Ident(value) => value.clone(),
        Expr::Func(name, args) => {
            let args: Vec<String> = args.iter().map(format_expr).collect();
            format!("{name}({})", args.join(", "))
        }
        Expr::Named(name, value) => format!("{name}: {}", format_expr(value)),
        Expr::Array(items) => {
            let items: Vec<String> = items.iter().map(format_expr).collect();
            format!("[{}]", items.join(", "))
        }
    }
}

fn emit_comments(out: &mut String, indent: usize, comments: &[Comment], _trailing: bool) {
    for comment in comments {
        out.push_str(&" ".repeat(indent));
        out.push_str(if comment.doc { "///" } else { "//" });
        let text = comment.text.trim_end();
        if !text.trim().is_empty() {
            out.push(' ');
            out.push_str(text.trim_start());
        }
        out.push('\n');
    }
}

fn emit_trailing(out: &mut String, comment: &Option<Comment>) {
    if let Some(comment) = comment {
        out.push_str(if comment.doc { "  ///" } else { "  //" });
        let text = comment.text.trim_end();
        if !text.trim().is_empty() {
            out.push(' ');
            out.push_str(text.trim_start());
        }
    }
}

pub fn quote_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            ch if ch.is_control() => {
                out.push_str(&format!("\\u{{{:x}}}", ch as u32));
            }
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}
