//! Schema diagnostics.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub line: usize,
    pub col: usize,
    pub file: Option<String>,
}

impl Diagnostic {
    pub fn new(code: &'static str, message: impl Into<String>, line: usize, col: usize) -> Self {
        Self {
            code,
            message: message.into(),
            line,
            col,
            file: None,
        }
    }

    pub fn with_file(mut self, file: impl Into<String>) -> Self {
        self.file = Some(file.into());
        self
    }
}

impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(file) = &self.file {
            write!(
                f,
                "{}:{}:{}: {} [{}]",
                file, self.line, self.col, self.message, self.code
            )
        } else {
            write!(
                f,
                "{}:{}: {} [{}]",
                self.line, self.col, self.message, self.code
            )
        }
    }
}

impl std::error::Error for Diagnostic {}
