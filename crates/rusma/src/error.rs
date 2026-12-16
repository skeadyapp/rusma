//! Rusma errors.

use std::fmt;

/// Errors returned by Rusma.
///
/// The enum is non-exhaustive so new categories can be added without a
/// breaking release. The wrapped `sqlx::Error` pins sqlx 0.9 for the 1.x line;
/// upgrading sqlx across a major version is treated as a breaking change.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    Database(sqlx::Error),
    NotFound,
    UniqueConstraint {
        constraint: Option<String>,
        source: Option<Box<sqlx::Error>>,
    },
    ForeignKeyConstraint {
        constraint: Option<String>,
        source: Option<Box<sqlx::Error>>,
    },
    NotNullConstraint {
        column: Option<String>,
        source: Option<Box<sqlx::Error>>,
    },
    Config(String),
    Migration(String),
    InvalidQuery(String),
}

impl Error {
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
