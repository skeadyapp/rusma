//! Rusma errors.

use std::fmt;

#[derive(Debug)]
pub enum Error {
    Database(sqlx::Error),
    NotFound,
    UniqueConstraint { constraint: Option<String> },
    ForeignKeyConstraint { constraint: Option<String> },
    NotNullConstraint { column: Option<String> },
    Config(String),
    Migration(String),
    InvalidQuery(String),
}

impl Error {
    pub fn from_sqlx(error: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db_error) = &error {
            let code = db_error.code().map(|code| code.into_owned());
            let message = db_error.message().to_string();
            if matches!(code.as_deref(), Some("23505") | Some("2067") | Some("1555"))
                || message.contains("UNIQUE constraint failed")
                || message.contains("Duplicate entry")
            {
                return Self::UniqueConstraint {
                    constraint: db_error.constraint().map(|value| value.to_string()),
                };
            }
            if matches!(code.as_deref(), Some("23503") | Some("787"))
                || message.contains("FOREIGN KEY constraint failed")
            {
                return Self::ForeignKeyConstraint {
                    constraint: db_error.constraint().map(|value| value.to_string()),
                };
            }
            if matches!(code.as_deref(), Some("23502") | Some("1299"))
                || message.contains("NOT NULL constraint failed")
            {
                return Self::NotNullConstraint { column: None };
            }
        }
        Self::Database(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(error) => write!(f, "database error: {error}"),
            Self::NotFound => f.write_str("record not found"),
            Self::UniqueConstraint { constraint } => match constraint {
                Some(name) => write!(f, "unique constraint failed: {name}"),
                None => f.write_str("unique constraint failed"),
            },
            Self::ForeignKeyConstraint { constraint } => match constraint {
                Some(name) => write!(f, "foreign key constraint failed: {name}"),
                None => f.write_str("foreign key constraint failed"),
            },
            Self::NotNullConstraint { column } => match column {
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
            _ => None,
        }
    }
}

impl From<sqlx::Error> for Error {
    fn from(error: sqlx::Error) -> Self {
        Self::from_sqlx(error)
    }
}
