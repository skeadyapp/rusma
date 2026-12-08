//! Hand-written lexer for the Prisma schema language.

use crate::diagnostic::Diagnostic;

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    String(String),
    Number(String),
    LBrace,
    RBrace,
    LParen,
    RParen,
    LBracket,
    RBracket,
    Equals,
    Comma,
    Colon,
    Dot,
    Question,
    At,
    AtAt,
    Comment { doc: bool, text: String },
    Eof,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub kind: TokenKind,
    pub line: usize,
    pub col: usize,
}

impl Token {
    pub fn is_comment(&self) -> bool {
        matches!(self.kind, TokenKind::Comment { .. })
    }
}

pub fn lex(input: &str) -> Result<Vec<Token>, Diagnostic> {
    let chars: Vec<char> = input.chars().collect();
    let mut lexer = Lexer {
        chars,
        pos: 0,
        line: 1,
        col: 1,
    };
    lexer.run()
}

struct Lexer {
    chars: Vec<char>,
    pos: usize,
    line: usize,
    col: usize,
}

impl Lexer {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.chars.get(self.pos).copied()?;
        self.pos += 1;
        if ch == '\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(ch)
    }

    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new("RUS0001", message, self.line, self.col)
    }

    fn run(&mut self) -> Result<Vec<Token>, Diagnostic> {
        let mut tokens = Vec::new();
        loop {
            while let Some(ch) = self.peek() {
                if ch.is_whitespace() {
                    self.bump();
                } else {
                    break;
                }
            }
            let line = self.line;
            let col = self.col;
            let Some(ch) = self.peek() else {
                tokens.push(Token {
                    kind: TokenKind::Eof,
                    line,
                    col,
                });
                break;
            };
            let kind = match ch {
                '{' => {
                    self.bump();
                    TokenKind::LBrace
                }
                '}' => {
                    self.bump();
                    TokenKind::RBrace
                }
                '(' => {
                    self.bump();
                    TokenKind::LParen
                }
                ')' => {
                    self.bump();
                    TokenKind::RParen
                }
                '[' => {
                    self.bump();
                    TokenKind::LBracket
                }
                ']' => {
                    self.bump();
                    TokenKind::RBracket
                }
                '=' => {
                    self.bump();
                    TokenKind::Equals
                }
                ',' => {
                    self.bump();
                    TokenKind::Comma
                }
                ':' => {
                    self.bump();
                    TokenKind::Colon
                }
                '?' => {
                    self.bump();
                    TokenKind::Question
                }
                '.' => {
                    self.bump();
                    TokenKind::Dot
                }
                '@' => {
                    self.bump();
                    if self.peek() == Some('@') {
                        self.bump();
                        TokenKind::AtAt
                    } else {
                        TokenKind::At
                    }
                }
                '"' => TokenKind::String(self.lex_string()?),
                '/' => self.lex_comment()?,
                '-' | '0'..='9' => TokenKind::Number(self.lex_number()?),
                ch if is_ident_start(ch) => TokenKind::Ident(self.lex_ident()),
                _ => {
                    return Err(self.error(format!("unexpected character `{ch}`")));
                }
            };
            tokens.push(Token { kind, line, col });
        }
        Ok(tokens)
    }

    fn lex_ident(&mut self) -> String {
        let mut out = String::new();
        while let Some(ch) = self.peek() {
            if is_ident_continue(ch) {
                out.push(ch);
                self.bump();
            } else {
                break;
            }
        }
        out
    }

    fn lex_number(&mut self) -> Result<String, Diagnostic> {
        let start_line = self.line;
        let start_col = self.col;
        let mut out = String::new();
        if self.peek() == Some('-') {
            out.push('-');
            self.bump();
        }
        let mut digits = 0;
        while let Some(ch) = self.peek() {
            if ch.is_ascii_digit() {
                out.push(ch);
                self.bump();
                digits += 1;
            } else {
                break;
            }
        }
        if digits == 0 {
            return Err(Diagnostic::new(
                "RUS0002",
                "expected digits after `-`",
                start_line,
                start_col,
            ));
        }
        if self.peek() == Some('.') && self.peek_at(1).is_some_and(|c| c.is_ascii_digit()) {
            out.push('.');
            self.bump();
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() {
                    out.push(ch);
                    self.bump();
                } else {
                    break;
                }
            }
        }
        if matches!(self.peek(), Some('e' | 'E')) {
            out.push('e');
            self.bump();
            if matches!(self.peek(), Some('+' | '-')) {
                out.push(self.bump().unwrap());
            }
            let mut exp_digits = 0;
            while let Some(ch) = self.peek() {
                if ch.is_ascii_digit() {
                    out.push(ch);
                    self.bump();
                    exp_digits += 1;
                } else {
                    break;
                }
            }
            if exp_digits == 0 {
                return Err(Diagnostic::new(
                    "RUS0002",
                    "expected digits after the exponent",
                    start_line,
                    start_col,
                ));
            }
        }
        Ok(out)
    }

    fn lex_string(&mut self) -> Result<String, Diagnostic> {
        let start_line = self.line;
        let start_col = self.col;
        self.bump();
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(Diagnostic::new(
                    "RUS0003",
                    "unterminated string",
                    start_line,
                    start_col,
                ));
            };
            match ch {
                '"' => return Ok(out),
                '\\' => {
                    let Some(escaped) = self.bump() else {
                        return Err(Diagnostic::new(
                            "RUS0003",
                            "unterminated escape sequence",
                            start_line,
                            start_col,
                        ));
                    };
                    match escaped {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '0' => out.push('\0'),
                        'u' => {
                            let code = self.lex_unicode_escape(start_line, start_col)?;
                            out.push(code);
                        }
                        other => {
                            return Err(Diagnostic::new(
                                "RUS0003",
                                format!("invalid escape sequence `\\{other}`"),
                                start_line,
                                start_col,
                            ));
                        }
                    }
                }
                other => out.push(other),
            }
        }
    }

    fn lex_unicode_escape(
        &mut self,
        start_line: usize,
        start_col: usize,
    ) -> Result<char, Diagnostic> {
        let braced = self.peek() == Some('{');
        if braced {
            self.bump();
        }
        let mut hex = String::new();
        while let Some(ch) = self.peek() {
            if braced && ch == '}' {
                self.bump();
                break;
            }
            if ch.is_ascii_hexdigit() {
                hex.push(ch);
                self.bump();
                if !braced && hex.len() == 4 {
                    break;
                }
            } else {
                break;
            }
        }
        if hex.is_empty() {
            return Err(Diagnostic::new(
                "RUS0004",
                "invalid unicode escape",
                start_line,
                start_col,
            ));
        }
        let value = u32::from_str_radix(&hex, 16).map_err(|_| {
            Diagnostic::new("RUS0004", "invalid unicode escape", start_line, start_col)
        })?;
        char::from_u32(value).ok_or_else(|| {
            Diagnostic::new("RUS0004", "invalid unicode escape", start_line, start_col)
        })
    }

    fn lex_comment(&mut self) -> Result<TokenKind, Diagnostic> {
        if self.peek_at(1) != Some('/') {
            return Err(self.error("expected `//` comment"));
        }
        self.bump();
        self.bump();
        let mut doc = false;
        if self.peek() == Some('/') && self.peek_at(1) != Some('/') {
            doc = true;
            self.bump();
        }
        let mut text = String::new();
        while let Some(ch) = self.peek() {
            if ch == '\n' {
                break;
            }
            if ch == '\r' {
                self.bump();
                continue;
            }
            text.push(ch);
            self.bump();
        }
        Ok(TokenKind::Comment { doc, text })
    }
}

fn is_ident_start(ch: char) -> bool {
    ch == '_' || ch.is_alphabetic()
}

fn is_ident_continue(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}
