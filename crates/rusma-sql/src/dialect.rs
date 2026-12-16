//! SQL dialects supported by Rusma.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Dialect {
    Postgres,
    Sqlite,
}

impl Dialect {
    pub fn postgres() -> Self {
        Self::Postgres
    }

    pub fn sqlite() -> Self {
        Self::Sqlite
    }

    pub fn placeholder(&self, index: usize) -> String {
        match self {
            Self::Postgres => format!("${index}"),
            Self::Sqlite => "?".to_string(),
        }
    }

    pub fn supports_returning(&self) -> bool {
        true
    }

    pub fn quote(&self, ident: &str) -> String {
        quote_ident(ident)
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Postgres => "postgresql",
            Self::Sqlite => "sqlite",
        }
    }
}

impl fmt::Display for Dialect {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Quote an SQL identifier with double quotes, doubling embedded quotes.
///
/// Identifiers come from the schema, which is trusted at build time, but they
/// can still contain quotes. Quoting here prevents a mapped table name from
/// breaking out of the identifier position.
pub fn quote_ident(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len() + 2);
    write_quoted(&mut out, ident);
    out
}

/// Write a quoted identifier straight into an existing buffer.
pub fn write_quoted(out: &mut String, ident: &str) {
    out.push('"');
    for ch in ident.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_identifiers() {
        assert_eq!(quote_ident("users"), "\"users\"");
        assert_eq!(quote_ident("weird\"name"), "\"weird\"\"name\"");
        assert_eq!(
            quote_ident("x; DROP TABLE users; --"),
            "\"x; DROP TABLE users; --\""
        );
    }

    #[test]
    fn placeholders_match_dialect() {
        assert_eq!(Dialect::Postgres.placeholder(3), "$3");
        assert_eq!(Dialect::Sqlite.placeholder(3), "?");
    }
}
