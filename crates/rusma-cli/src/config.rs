//! Configuration loading for the Rusma CLI.

use std::path::PathBuf;

pub const DEFAULT_SCHEMA: &str = "prisma/schema.prisma";
pub const DEFAULT_OUT: &str = "src/rusma";

#[derive(Debug, Clone)]
pub struct Config {
    pub root: PathBuf,
    pub schema: PathBuf,
    pub out: PathBuf,
    pub url: Option<String>,
    pub shadow_url: Option<String>,
    pub max_connections: u32,
    pub acquire_timeout_secs: u64,
    pub test_before_acquire: bool,
}

impl Config {
    pub fn load(root: impl Into<PathBuf>) -> Result<Self, String> {
        let root = root.into();
        let mut config = Self {
            schema: root.join(DEFAULT_SCHEMA),
            out: root.join(DEFAULT_OUT),
            url: std::env::var("DATABASE_URL").ok(),
            shadow_url: std::env::var("SHADOW_DATABASE_URL").ok(),
            max_connections: 10,
            acquire_timeout_secs: 30,
            test_before_acquire: false,
            root: root.clone(),
        };
        if let Ok(env_text) = std::fs::read_to_string(root.join(".env")) {
            load_env(&env_text);
        }
        let toml_path = root.join("rusma.toml");
        if let Ok(text) = std::fs::read_to_string(&toml_path) {
            apply_toml(&mut config, &text)?;
        }
        if config.url.is_none() {
            config.url = std::env::var("DATABASE_URL").ok();
        }
        Ok(config)
    }

    pub fn schema_path(&self, override_path: Option<&str>) -> PathBuf {
        match override_path {
            Some(value) => self.root.join(value),
            None => self.schema.clone(),
        }
    }

    pub fn client_options(&self) -> rusma::ClientOptions {
        rusma::ClientOptions {
            max_connections: self.max_connections,
            acquire_timeout: std::time::Duration::from_secs(self.acquire_timeout_secs),
            test_before_acquire: self.test_before_acquire,
            ..rusma::ClientOptions::default()
        }
    }
}

fn apply_toml(config: &mut Config, text: &str) -> Result<(), String> {
    let mut section = String::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        let value = value
            .strip_prefix('"')
            .and_then(|value| value.strip_suffix('"'))
            .unwrap_or(value)
            .to_string();
        match (section.as_str(), key) {
            ("", "schema") => config.schema = config.root.join(expand(&value)?),
            ("generate", "out") => config.out = config.root.join(expand(&value)?),
            // Connection URLs are optional: `fmt`, `check`, and `generate` run
            // without a database, so an unset variable leaves the URL unset
            // instead of failing the whole command.
            ("database", "url") => config.url = expand_refs(&value, false)?,
            ("database", "shadow_url") => config.shadow_url = expand_refs(&value, false)?,
            ("database", "max_connections") => {
                let value = expand(&value)?;
                config.max_connections = value
                    .parse()
                    .map_err(|_| format!("invalid max_connections `{value}`"))?;
            }
            ("database", "acquire_timeout_secs") => {
                let value = expand(&value)?;
                config.acquire_timeout_secs = value
                    .parse()
                    .map_err(|_| format!("invalid acquire_timeout_secs `{value}`"))?;
            }
            ("database", "test_before_acquire") => {
                let value = expand(&value)?;
                config.test_before_acquire = value
                    .parse()
                    .map_err(|_| format!("invalid test_before_acquire `{value}`"))?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn expand(value: &str) -> Result<String, String> {
    expand_refs(value, true)?.ok_or_else(|| "environment variable is not set".to_string())
}

/// Expand `${VAR}` references. When `required` is false an unset variable
/// yields `None` instead of an error.
fn expand_refs(value: &str, required: bool) -> Result<Option<String>, String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(index) = rest.find("${") {
        out.push_str(&rest[..index]);
        let Some(end) = rest[index..].find('}') else {
            out.push_str(&rest[index..]);
            return Ok(Some(out));
        };
        let name = &rest[index + 2..index + end];
        match std::env::var(name) {
            Ok(replacement) => out.push_str(&replacement),
            Err(_) if required => {
                return Err(format!(
                    "environment variable `{name}` is referenced but is not set"
                ));
            }
            Err(_) => return Ok(None),
        }
        rest = &rest[index + end + 1..];
    }
    out.push_str(rest);
    Ok(Some(out))
}

fn load_env(text: &str) {
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if std::env::var_os(key).is_some() {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'');
        // SAFETY: the CLI is single-threaded before any worker starts.
        unsafe { std::env::set_var(key, value) };
    }
}
