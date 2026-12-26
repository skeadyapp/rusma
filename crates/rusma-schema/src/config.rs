//! Shared `rusma.toml` and `.env` parsing helpers for the CLI and `query!` macro.

use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TomlItem {
    Section {
        name: String,
        line: usize,
    },
    Entry {
        section: String,
        key: String,
        value: String,
        line: usize,
    },
}

/// Parse the small TOML subset used by `rusma.toml`.
///
/// Supports `[section]` headers and `key = value` lines with double or single
/// quoted strings and `#` comments. Unknown syntax is an error rather than
/// being skipped.
pub fn parse_toml(text: &str) -> Result<Vec<TomlItem>, String> {
    let mut items = Vec::new();
    let mut section = String::new();
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let content = strip_comment(raw).trim();
        if content.is_empty() {
            continue;
        }
        if let Some(rest) = content.strip_prefix('[') {
            let Some(inner) = rest.strip_suffix(']') else {
                return Err(format!("rusma.toml:{line}: invalid section header"));
            };
            let name = inner.trim();
            if name.is_empty() {
                return Err(format!("rusma.toml:{line}: empty section name"));
            }
            section = name.to_string();
            items.push(TomlItem::Section {
                name: section.clone(),
                line,
            });
            continue;
        }
        let Some((key, value)) = content.split_once('=') else {
            return Err(format!("rusma.toml:{line}: expected `key = value`"));
        };
        let key = key.trim();
        if key.is_empty() {
            return Err(format!("rusma.toml:{line}: missing key before `=`"));
        }
        let value =
            parse_value(value.trim()).map_err(|message| format!("rusma.toml:{line}: {message}"))?;
        items.push(TomlItem::Entry {
            section: section.clone(),
            key: key.to_string(),
            value,
            line,
        });
    }
    Ok(items)
}

fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        match quote {
            Some(active) => {
                if escaped {
                    escaped = false;
                } else if active == '"' && ch == '\\' {
                    escaped = true;
                } else if ch == active {
                    quote = None;
                }
            }
            None => match ch {
                '#' => return &line[..index],
                '"' | '\'' => quote = Some(ch),
                _ => {}
            },
        }
    }
    line
}

fn parse_value(raw: &str) -> Result<String, String> {
    if raw.is_empty() {
        return Err("missing value".to_string());
    }
    let first = raw.chars().next().unwrap_or_default();
    if first != '"' && first != '\'' {
        return Ok(raw.to_string());
    }
    let mut escaped = false;
    let mut close = None;
    for (index, ch) in raw.char_indices().skip(1) {
        if escaped {
            escaped = false;
            continue;
        }
        if first == '"' && ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == first {
            close = Some(index);
            break;
        }
    }
    let Some(close) = close else {
        return Err("unterminated string".to_string());
    };
    if !raw[close + 1..].trim().is_empty() {
        return Err("unexpected characters after string".to_string());
    }
    Ok(raw[1..close].to_string())
}

/// Resolve the active schema path from `rusma.toml` and `RUSMA_SCHEMA`.
///
/// Both the CLI and the `query!` macro use this so they always read the same
/// file. `lookup` resolves `${VAR}` placeholders; callers decide whether that
/// includes `.env`.
pub fn resolve_schema_path<F>(
    root: &Path,
    toml_text: Option<&str>,
    env_schema: Option<&str>,
    lookup: &F,
) -> Result<PathBuf, String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut path = root.join("prisma/schema.prisma");
    if let Some(text) = toml_text {
        for item in parse_toml(text)? {
            if let TomlItem::Entry {
                section,
                key,
                value,
                ..
            } = item
                && section.is_empty()
                && key == "schema"
            {
                let expanded = expand_refs_with(&value, true, lookup)?
                    .ok_or_else(|| "environment variable is not set".to_string())?;
                path = root.join(safe_relative(&expanded, "schema")?);
            }
        }
    }
    if let Some(value) = env_schema
        && !value.is_empty()
    {
        path = resolve_path(root, value);
    }
    Ok(path)
}

/// Parse `.env` lines into `(key, value)` pairs.
pub fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'');
        entries.push((key.to_string(), value.to_string()));
    }
    entries
}

/// Join a relative path to `root`, leaving absolute paths untouched.
pub fn resolve_path(root: &Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

/// Reject absolute paths and `..` segments so a checked-in `rusma.toml`
/// cannot make the CLI or macro read or write outside the project directory.
pub fn safe_relative(value: &str, key: &str) -> Result<PathBuf, String> {
    if value.trim().is_empty() {
        return Err(format!(
            "`{key}` in rusma.toml must not be empty or point to the project root"
        ));
    }
    let path = PathBuf::from(value);
    if path.is_absolute()
        || has_drive_prefix(value)
        || path.components().any(|component| {
            matches!(
                component,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(format!(
            "`{key}` in rusma.toml must be a relative path inside the project directory"
        ));
    }
    let normalized = normalize_path(&path);
    if normalized.as_os_str().is_empty() {
        return Err(format!(
            "`{key}` in rusma.toml must not be empty or point to the project root"
        ));
    }
    Ok(normalized)
}

/// Resolve a path lexically without touching the filesystem: `.` segments are
/// dropped and `..` pops the previous normal segment when possible.
pub fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve a CLI path flag relative to `root` (absolute values are kept).
/// Empty values and values that normalize to `root` itself are rejected so
/// `--out .` or `--schema ""` cannot target the project directory.
pub fn resolve_project_path(root: &Path, value: &str, key: &str) -> Result<PathBuf, String> {
    if value.trim().is_empty() {
        return Err(format!("`{key}` must not be empty"));
    }
    let path = PathBuf::from(value);
    let resolved = if path.is_absolute() {
        path
    } else {
        root.join(path)
    };
    let normalized = normalize_path(&resolved);
    if normalized == normalize_path(root) {
        return Err(format!(
            "`{key}` must not point to the project root directory"
        ));
    }
    Ok(resolved)
}

/// On Unix, `C:/path` looks like a relative path. Reject drive-letter prefixes
/// on every platform so a shared `rusma.toml` stays inside the project.
fn has_drive_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub fn expand(value: &str) -> Result<String, String> {
    expand_refs(value, true)?.ok_or_else(|| "environment variable is not set".to_string())
}

/// Expand `${VAR}` references using the process environment. When `required`
/// is false an unset variable yields `None` instead of an error.
pub fn expand_refs(value: &str, required: bool) -> Result<Option<String>, String> {
    expand_refs_with(value, required, &|name| std::env::var(name).ok())
}

/// Expand `${VAR}` references with a custom variable lookup.
pub fn expand_refs_with<F>(
    value: &str,
    required: bool,
    lookup: &F,
) -> Result<Option<String>, String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut out = String::new();
    let mut rest = value;
    while let Some(index) = rest.find("${") {
        out.push_str(&rest[..index]);
        let Some(end) = rest[index..].find('}') else {
            out.push_str(&rest[index..]);
            return Ok(Some(out));
        };
        let name = &rest[index + 2..index + end];
        match lookup(name) {
            Some(replacement) => out.push_str(&replacement),
            None if required => {
                return Err(format!(
                    "environment variable `{name}` is referenced but is not set"
                ));
            }
            None => return Ok(None),
        }
        rest = &rest[index + end + 1..];
    }
    out.push_str(rest);
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_outside_quotes_and_rejects_invalid_lines() {
        let items = parse_toml(
            "schema = \"a#b.prisma\" # trailing\n[generate]\nout = 'src/rusma' # note\n",
        )
        .expect("toml");
        assert_eq!(
            items,
            vec![
                TomlItem::Entry {
                    section: String::new(),
                    key: "schema".to_string(),
                    value: "a#b.prisma".to_string(),
                    line: 1,
                },
                TomlItem::Section {
                    name: "generate".to_string(),
                    line: 2,
                },
                TomlItem::Entry {
                    section: "generate".to_string(),
                    key: "out".to_string(),
                    value: "src/rusma".to_string(),
                    line: 3,
                },
            ]
        );
        for bad in [
            "schema = \"unterminated\n",
            "schema = \"a\" extra\n",
            "schema\n",
            "[generate\n",
        ] {
            assert!(parse_toml(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn expands_variables_with_custom_lookup() {
        let lookup = |name: &str| (name == "DIR").then(|| "prisma".to_string());
        assert_eq!(
            expand_refs_with("${DIR}/schema.prisma", true, &lookup).unwrap(),
            Some("prisma/schema.prisma".to_string())
        );
        assert!(expand_refs_with("${MISSING}/schema.prisma", true, &lookup).is_err());
        assert_eq!(
            expand_refs_with("${MISSING}/schema.prisma", false, &lookup).unwrap(),
            None
        );
    }

    #[test]
    fn rejects_paths_outside_the_project() {
        assert!(safe_relative("../escape.prisma", "schema").is_err());
        assert!(safe_relative("/tmp/escape.prisma", "schema").is_err());
        assert!(safe_relative("C:/escape/schema.prisma", "schema").is_err());
        assert!(safe_relative("prisma/schema.prisma", "schema").is_ok());
        for empty in ["", " ", ".", "./", "a/.."] {
            assert!(safe_relative(empty, "out").is_err(), "{empty:?}");
        }
    }

    #[test]
    fn rejects_cli_paths_that_resolve_to_the_root() {
        let root = Path::new("/project");
        for value in ["", " ", ".", "./", "sub/.."] {
            assert!(
                resolve_project_path(root, value, "--out").is_err(),
                "{value:?}"
            );
        }
        assert_eq!(
            resolve_project_path(root, "src/rusma", "--out").unwrap(),
            root.join("src/rusma")
        );
    }
}
