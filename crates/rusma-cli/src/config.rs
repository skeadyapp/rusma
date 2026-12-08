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
}

impl Config {
    pub fn load(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let mut config = Self {
            schema: root.join(DEFAULT_SCHEMA),
            out: root.join(DEFAULT_OUT),
            url: std::env::var("DATABASE_URL").ok(),
            shadow_url: std::env::var("SHADOW_DATABASE_URL").ok(),
            root: root.clone(),
        };
        if let Ok(env_text) = std::fs::read_to_string(root.join(".env")) {
            load_env(&env_text);
        }
        let toml_path = root.join("rusma.toml");
        if let Ok(text) = std::fs::read_to_string(&toml_path) {
            apply_toml(&mut config, &text);
        }
        if config.url.is_none() {
            config.url = std::env::var("DATABASE_URL").ok();
        }
        config
    }

    pub fn schema_path(&self, override_path: Option<&str>) -> PathBuf {
        match override_path {
            Some(value) => self.root.join(value),
            None => self.schema.clone(),
        }
    }
}

fn apply_toml(config: &mut Config, text: &str) {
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
        let value = expand(&value);
        match (section.as_str(), key) {
            ("", "schema") => config.schema = config.root.join(value),
            ("generate", "out") => config.out = config.root.join(value),
            ("database", "url") => config.url = Some(value),
            ("database", "shadow_url") => config.shadow_url = Some(value),
            _ => {}
        }
    }
}

fn expand(value: &str) -> String {
    let mut out = String::new();
    let mut rest = value;
    while let Some(index) = rest.find("${") {
        out.push_str(&rest[..index]);
        let Some(end) = rest[index..].find('}') else {
            out.push_str(&rest[index..]);
            return out;
        };
        let name = &rest[index + 2..index + end];
        let replacement = std::env::var(name).unwrap_or_default();
        out.push_str(&replacement);
        rest = &rest[index + end + 1..];
    }
    out.push_str(rest);
    out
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
