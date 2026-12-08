//! Name conversion and Rust identifier helpers.

const KEYWORDS: &[&str] = &[
    "as", "break", "const", "continue", "crate", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return",
    "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use", "where",
    "while", "async", "await", "dyn", "abstract", "become", "box", "do", "final", "macro",
    "override", "priv", "typeof", "unsized", "virtual", "yield", "try", "gen",
];

pub fn to_snake_case(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 4);
    let chars: Vec<char> = value.chars().collect();
    for (index, ch) in chars.iter().enumerate() {
        if ch.is_uppercase() {
            let previous = index.checked_sub(1).map(|position| chars[position]);
            let next = chars.get(index + 1);
            let boundary = previous
                .is_some_and(|prev| prev.is_lowercase() || prev.is_ascii_digit())
                || (previous.is_some_and(|prev| prev.is_uppercase())
                    && next.is_some_and(|next| next.is_lowercase()));
            if boundary && !out.ends_with('_') {
                out.push('_');
            }
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
        } else if ch.is_alphanumeric() || *ch == '_' {
            out.push(*ch);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        out.push('_');
    }
    out
}

pub fn is_keyword(value: &str) -> bool {
    KEYWORDS.contains(&value)
}

pub fn rust_ident(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    for (index, ch) in value.chars().enumerate() {
        if (index == 0 && (ch.is_alphabetic() || ch == '_'))
            || (index > 0 && (ch.is_alphanumeric() || ch == '_'))
        {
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
    if matches!(out.as_str(), "self" | "Self" | "super" | "crate") {
        out.push('_');
        return out;
    }
    if is_keyword(&out) {
        return format!("r#{out}");
    }
    out
}

pub fn field_ident(name: &str) -> String {
    rust_ident(&to_snake_case(name))
}

pub fn type_ident(name: &str) -> String {
    rust_ident(name)
}

pub fn upper_snake(value: &str) -> String {
    to_snake_case(value).to_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_cases_camel_and_acronyms() {
        assert_eq!(to_snake_case("createdAt"), "created_at");
        assert_eq!(to_snake_case("URL"), "url");
        assert_eq!(to_snake_case("userID"), "user_id");
        assert_eq!(to_snake_case("HTTPServer"), "http_server");
    }

    #[test]
    fn escapes_keywords() {
        assert_eq!(rust_ident("type"), "r#type");
        assert_eq!(rust_ident("self"), "self_");
        assert_eq!(rust_ident("normal"), "normal");
    }
}
