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
    pub max_connections: u32,
    pub acquire_timeout_secs: u64,
    pub test_before_acquire: bool,
    pub sqlite_synchronous: rusma::SqliteSynchronous,
    pub pg_ssl_mode: Option<rusma::PgSslMode>,
    pub pg_ssl_root_cert: Option<PathBuf>,
}

impl Config {
    pub fn load(root: impl Into<PathBuf>) -> Result<Self, String> {
        let root = root.into();
        let mut config = Self {
            schema: root.join(DEFAULT_SCHEMA),
            out: root.join(DEFAULT_OUT),
            url: std::env::var("DATABASE_URL").ok(),
            max_connections: 10,
            acquire_timeout_secs: 30,
            test_before_acquire: false,
            sqlite_synchronous: rusma::SqliteSynchronous::Full,
            pg_ssl_mode: None,
            pg_ssl_root_cert: None,
            root: root.clone(),
        };
        if let Ok(env_text) = std::fs::read_to_string(root.join(".env")) {
            load_env(&env_text);
        }
        let toml_path = root.join("rusma.toml");
        if let Ok(text) = std::fs::read_to_string(&toml_path) {
            apply_toml(&mut config, &text)?;
        }
        if let Ok(value) = std::env::var("RUSMA_SCHEMA")
            && !value.is_empty()
        {
            config.schema = schema_override(&root, &value);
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
        rusma::ClientOptions::default()
            .with_max_connections(self.max_connections)
            .with_acquire_timeout(std::time::Duration::from_secs(self.acquire_timeout_secs))
            .with_test_before_acquire(self.test_before_acquire)
            .with_sqlite_synchronous(self.sqlite_synchronous)
            .with_pg_ssl_mode(self.pg_ssl_mode)
            .with_pg_ssl_root_cert(self.pg_ssl_root_cert.clone())
    }
}

fn schema_override(root: &std::path::Path, value: &str) -> PathBuf {
    let path = PathBuf::from(value);
    if path.is_absolute() {
        path
    } else {
        root.join(path)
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
            let name = line[1..line.len() - 1].trim();
            if !matches!(name, "generate" | "database") {
                return Err(format!("unknown section `[{name}]` in rusma.toml"));
            }
            section = name.to_string();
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
            // Paths from rusma.toml stay inside the project. Explicit CLI
            // flags (`--schema`, `--out`) are not constrained.
            ("", "schema") => {
                config.schema = config.root.join(safe_relative(&expand(&value)?, "schema")?);
            }
            ("generate", "out") => {
                config.out = config
                    .root
                    .join(safe_relative(&expand(&value)?, "generate.out")?);
            }
            // Connection URLs are optional: `fmt`, `check`, and `generate` run
            // without a database, so an unset variable leaves the URL unset
            // instead of failing the whole command.
            ("database", "url") => config.url = expand_refs(&value, false)?,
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
            ("database", "sqlite_synchronous") => {
                config.sqlite_synchronous = match value.as_str() {
                    "full" => rusma::SqliteSynchronous::Full,
                    "normal" => rusma::SqliteSynchronous::Normal,
                    "off" => rusma::SqliteSynchronous::Off,
                    other => {
                        return Err(format!(
                            "invalid sqlite_synchronous `{other}`; use full, normal or off"
                        ));
                    }
                };
            }
            ("database", "sslmode") => {
                config.pg_ssl_mode = Some(value.parse::<rusma::PgSslMode>()?);
            }
            ("database", "ssl_root_cert") => {
                if let Some(path) = expand_refs(&value, false)? {
                    let path = PathBuf::from(path);
                    config.pg_ssl_root_cert = Some(if path.is_absolute() {
                        path
                    } else {
                        config.root.join(path)
                    });
                }
            }
            _ => {
                let where_ = if section.is_empty() {
                    "rusma.toml".to_string()
                } else {
                    format!("[{}] in rusma.toml", section)
                };
                return Err(format!("unknown key `{key}` in {where_}"));
            }
        }
    }
    Ok(())
}

/// Reject absolute paths and `..` segments so a checked-in `rusma.toml`
/// cannot make the CLI write outside the project directory.
fn safe_relative(value: &str, key: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if path.is_absolute()
        || has_drive_prefix(value)
        || path.components().any(|component| {
            matches!(
                component,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(format!(
            "`{key}` in rusma.toml must be a relative path inside the project directory"
        ));
    }
    Ok(path)
}

/// On Unix, `C:/path` looks like a relative path. Reject drive-letter prefixes
/// on every platform so a shared `rusma.toml` stays inside the project.
fn has_drive_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pool_and_sqlite_options() {
        let dir = std::env::temp_dir().join(format!(
            "rusma-config-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rusma.toml"),
            "[database]\nurl = \"sqlite:dev.db\"\nmax_connections = 4\n\
             test_before_acquire = true\nsqlite_synchronous = \"normal\"\n",
        )
        .unwrap();
        let config = Config::load(&dir).unwrap();
        assert_eq!(config.max_connections, 4);
        assert!(config.test_before_acquire);
        assert_eq!(config.sqlite_synchronous, rusma::SqliteSynchronous::Normal);
        assert_eq!(config.url.as_deref(), Some("sqlite:dev.db"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_unknown_sqlite_synchronous() {
        let dir = std::env::temp_dir().join(format!(
            "rusma-config-bad-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rusma.toml"),
            "[database]\nurl = \"sqlite:dev.db\"\nsqlite_synchronous = \"fast\"\n",
        )
        .unwrap();
        assert!(Config::load(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_paths_outside_the_project() {
        let dir = std::env::temp_dir().join(format!(
            "rusma-config-escape-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for toml in [
            "[generate]\nout = \"../escape\"\n",
            "[generate]\nout = \"/tmp/escape\"\n",
            "schema = \"../schema.prisma\"\n",
            "schema = \"C:/escape/schema.prisma\"\n",
        ] {
            std::fs::write(dir.join("rusma.toml"), toml).unwrap();
            assert!(Config::load(&dir).is_err(), "{toml}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_windows_drive_paths_on_every_platform() {
        assert!(safe_relative("C:/escape/schema.prisma", "schema").is_err());
        assert!(safe_relative("c:\\escape\\schema.prisma", "schema").is_err());
        assert!(safe_relative("prisma/schema.prisma", "schema").is_ok());
    }

    #[test]
    fn rejects_unknown_keys_sections_and_shadow_url() {
        let dir = std::env::temp_dir().join(format!(
            "rusma-config-unknown-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for toml in [
            "[database]\nurl = \"sqlite:dev.db\"\nsslmodee = \"require\"\n",
            "[bogus]\nkey = \"value\"\n",
            "[database]\nurl = \"sqlite:dev.db\"\nshadow_url = \"sqlite:shadow.db\"\n",
        ] {
            std::fs::write(dir.join("rusma.toml"), toml).unwrap();
            assert!(Config::load(&dir).is_err(), "{toml}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schema_override_keeps_absolute_paths_and_joins_relative_paths() {
        let root = PathBuf::from("/project");
        assert_eq!(
            schema_override(&root, "schemas/main.prisma"),
            root.join("schemas/main.prisma")
        );
        let absolute = if cfg!(windows) {
            PathBuf::from("C:/tmp/schema.prisma")
        } else {
            PathBuf::from("/tmp/schema.prisma")
        };
        assert_eq!(schema_override(&root, absolute.to_str().unwrap()), absolute);
    }

    #[test]
    fn parses_tls_options() {
        let dir = std::env::temp_dir().join(format!(
            "rusma-config-tls-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("rusma.toml"),
            "[database]\nurl = \"postgresql://localhost/db\"\nsslmode = \"verify-full\"\nssl_root_cert = \"certs/ca.pem\"\n",
        )
        .unwrap();
        let config = Config::load(&dir).unwrap();
        let options = config.client_options();
        assert_eq!(options.pg_ssl_mode, Some(rusma::PgSslMode::VerifyFull));
        assert_eq!(
            options.pg_ssl_root_cert.as_deref(),
            Some(dir.join("certs/ca.pem").as_path())
        );

        std::fs::write(
            dir.join("rusma.toml"),
            "[database]\nurl = \"postgresql://localhost/db\"\nsslmode = \"sometimes\"\n",
        )
        .unwrap();
        assert!(Config::load(&dir).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
