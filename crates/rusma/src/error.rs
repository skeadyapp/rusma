//! Rusma errors.

use std::fmt;

/// Errors returned by Rusma.
///
/// The enum is non-exhaustive so new categories can be added without a
/// breaking release. The wrapped `sqlx::Error` is part of the public API;
/// upgrading sqlx across a major version is treated as a breaking change.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// A database error not classified by a more specific variant.
    Database(sqlx::Error),
    /// A required row was not found.
    NotFound,
    /// A unique or primary-key constraint was violated.
    UniqueConstraint {
        /// Name of the violated constraint, when the database reports one.
        constraint: Option<String>,
        /// The original sqlx error.
        source: Option<Box<sqlx::Error>>,
    },
    /// A foreign-key constraint was violated.
    ForeignKeyConstraint {
        /// Name of the violated constraint, when the database reports one.
        constraint: Option<String>,
        /// The original sqlx error.
        source: Option<Box<sqlx::Error>>,
    },
    /// A `NOT NULL` constraint was violated.
    NotNullConstraint {
        /// Name of the column, when the database reports one.
        column: Option<String>,
        /// The original sqlx error.
        source: Option<Box<sqlx::Error>>,
    },
    /// Invalid configuration or database URL.
    Config(String),
    /// A migration could not be prepared or applied.
    Migration(String),
    /// A migration could not acquire the SQLite write lock before its timeout.
    MigrationLocked(String),
    /// A query input is invalid before the database executes it.
    InvalidQuery(String),
}

impl Error {
    /// Classify a sqlx error into a Rusma error.
    pub fn from_sqlx(error: sqlx::Error) -> Self {
        enum Kind {
            Unique(Option<String>),
            ForeignKey(Option<String>),
            NotNull,
        }
        let kind = if let sqlx::Error::Database(db_error) = &error {
            let code = db_error.code().map(|code| code.into_owned());
            let message = db_error.message().to_string();
            if matches!(code.as_deref(), Some("23505") | Some("2067") | Some("1555"))
                || message.contains("UNIQUE constraint failed")
                || message.contains("Duplicate entry")
            {
                Some(Kind::Unique(
                    db_error.constraint().map(|value| value.to_string()),
                ))
            } else if matches!(code.as_deref(), Some("23503") | Some("787"))
                || message.contains("FOREIGN KEY constraint failed")
            {
                Some(Kind::ForeignKey(
                    db_error.constraint().map(|value| value.to_string()),
                ))
            } else if matches!(code.as_deref(), Some("23502") | Some("1299"))
                || message.contains("NOT NULL constraint failed")
            {
                Some(Kind::NotNull)
            } else {
                None
            }
        } else {
            None
        };
        match kind {
            Some(Kind::Unique(constraint)) => Self::UniqueConstraint {
                constraint,
                source: Some(Box::new(error)),
            },
            Some(Kind::ForeignKey(constraint)) => Self::ForeignKeyConstraint {
                constraint,
                source: Some(Box::new(error)),
            },
            Some(Kind::NotNull) => Self::NotNullConstraint {
                column: None,
                source: Some(Box::new(error)),
            },
            None => Self::Database(error),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::NotFound => f.write_str("record not found"),
            Self::UniqueConstraint { constraint, .. } => match constraint {
                Some(name) => write!(f, "unique constraint failed: {name}"),
                None => f.write_str("unique constraint failed"),
            },
            Self::ForeignKeyConstraint { constraint, .. } => match constraint {
                Some(name) => write!(f, "foreign key constraint failed: {name}"),
                None => f.write_str("foreign key constraint failed"),
            },
            Self::NotNullConstraint { column, .. } => match column {
                Some(name) => write!(f, "not null constraint failed: {name}"),
                None => f.write_str("not null constraint failed"),
            },
            Self::Config(message) => write!(f, "configuration error: {message}"),
            Self::Migration(message) => write!(f, "migration error: {message}"),
            Self::MigrationLocked(message) => write!(f, "migration locked: {message}"),
            Self::InvalidQuery(message) => write!(f, "invalid query: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Database(error) => Some(error),
            Self::UniqueConstraint {
                source: Some(error),
                ..
            }
            | Self::ForeignKeyConstraint {
                source: Some(error),
                ..
            }
            | Self::NotNullConstraint {
                source: Some(error),
                ..
            } => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::from_sqlx(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_locked_displays_and_has_no_source() {
        let error = Error::MigrationLocked("another process holds the lock".into());
        assert_eq!(
            error.to_string(),
            "migration locked: another process holds the lock"
        );
        assert!(std::error::Error::source(&error).is_none());
    }
}
