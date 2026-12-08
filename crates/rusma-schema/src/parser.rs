//! Recursive descent parser for the Prisma schema language.

use crate::ast::{
    Arity, AttrLevel, Attribute, AttributeArg, Comment, CompositeType, ConfigEntry, Datasource,
    EnumDef, EnumVariant, Expr, Field, FieldType, Generator, Item, Model, Schema, Span, View,
};
use crate::diagnostic::Diagnostic;
use crate::lexer::{Token, TokenKind, lex};

type BlockBody = (Vec<Field>, Vec<Attribute>, Vec<Comment>);

pub fn parse(input: &str) -> Result<Schema, Diagnostic> {
    let tokens = lex(input)?;
    let mut parser = Parser::new(tokens);
    parser.parse_schema()
}

struct Parser {
    tokens: Vec<Token>,
    pos: usize,
    last_line: usize,
    expr_depth: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            pos: 0,
            last_line: 1,
            expr_depth: 0,
        }
    }

    fn peek(&self) -> &TokenKind {
        &self.tokens[self.pos].kind
    }

    fn peek_at(&self, offset: usize) -> &TokenKind {
        self.tokens
            .get(self.pos + offset)
            .map(|token| &token.kind)
            .unwrap_or(&TokenKind::Eof)
    }

    fn token(&self) -> &Token {
        &self.tokens[self.pos]
    }

    fn span(&self) -> Span {
        Span::new(self.token().line, self.token().col)
    }

    fn advance(&mut self) -> Token {
        let token = self.tokens[self.pos].clone();
        if self.pos + 1 < self.tokens.len() {
            self.pos += 1;
        }
        if !token.is_comment() {
            self.last_line = token.line;
        }
        token
    }

    fn error_here(&self, message: impl Into<String>) -> Diagnostic {
        let token = self.token();
        Diagnostic::new("RUS0010", message, token.line, token.col)
    }

    fn expect(&mut self, kind: TokenKind, what: &str) -> Result<Token, Diagnostic> {
        if std::mem::discriminant(self.peek()) == std::mem::discriminant(&kind) {
            Ok(self.advance())
        } else {
            Err(self.error_here(format!("expected {what}")))
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<String, Diagnostic> {
        match self.peek().clone() {
            TokenKind::Ident(value) => {
                self.advance();
                Ok(value)
            }
            _ => Err(self.error_here(format!("expected {what}"))),
        }
    }

    fn take_comments(&mut self) -> Vec<Comment> {
        let mut comments = Vec::new();
        while let TokenKind::Comment { doc, text } = self.peek().clone() {
            self.advance();
            comments.push(Comment::new(doc, text));
        }
        comments
    }

    /// Consume comments only when the next significant token is `@`.
    /// Otherwise leave them for the next field so doc comments survive.
    fn take_comments_before_at(&mut self) -> Option<Vec<Comment>> {
        let mut offset = 0;
        loop {
            match self.peek_at(offset) {
                TokenKind::Comment { .. } => offset += 1,
                TokenKind::At => break,
                _ => return None,
            }
        }
        Some(self.take_comments())
    }

    fn take_trailing(&mut self) -> Option<Comment> {
        if let TokenKind::Comment { doc, text } = self.peek().clone()
            && self.token().line == self.last_line
        {
            self.advance();
            return Some(Comment::new(doc, text));
        }
        None
    }

    fn parse_schema(&mut self) -> Result<Schema, Diagnostic> {
        let mut items = Vec::new();
        let trailing;
        loop {
            let leading = self.take_comments();
            if matches!(self.peek(), TokenKind::Eof) {
                trailing = leading;
                break;
            }
            let span = self.span();
            let keyword = match self.peek().clone() {
                TokenKind::Ident(value) => value,
                _ => return Err(self.error_here("expected a top-level declaration")),
            };
            let item = match keyword.as_str() {
                "datasource" => Item::Datasource(self.parse_datasource(leading, span)?),
                "generator" => Item::Generator(self.parse_generator(leading, span)?),
                "model" => Item::Model(self.parse_model(leading, span)?),
                "enum" => Item::Enum(self.parse_enum(leading, span)?),
                "view" => Item::View(self.parse_view(leading, span)?),
                "type" => Item::Composite(self.parse_composite(leading, span)?),
                other => {
                    return Err(self.error_here(format!("unknown top-level declaration `{other}`")));
                }
            };
            items.push(item);
        }
        Ok(Schema { items, trailing })
    }

    fn parse_datasource(
        &mut self,
        leading: Vec<Comment>,
        span: Span,
    ) -> Result<Datasource, Diagnostic> {
        self.expect_ident("`datasource`")?;
        let name = self.expect_ident("datasource name")?;
        self.expect(TokenKind::LBrace, "`{`")?;
        let (entries, inner_trailing) = self.parse_config_entries()?;
        let trailing = self.take_trailing();
        Ok(Datasource {
            name,
            entries,
            leading,
            inner_trailing,
            trailing,
            span,
        })
    }

    fn parse_generator(
        &mut self,
        leading: Vec<Comment>,
        span: Span,
    ) -> Result<Generator, Diagnostic> {
        self.expect_ident("`generator`")?;
        let name = self.expect_ident("generator name")?;
        self.expect(TokenKind::LBrace, "`{`")?;
        let (entries, inner_trailing) = self.parse_config_entries()?;
        let trailing = self.take_trailing();
        Ok(Generator {
            name,
            entries,
            leading,
            inner_trailing,
            trailing,
            span,
        })
    }

    fn parse_config_entries(&mut self) -> Result<(Vec<ConfigEntry>, Vec<Comment>), Diagnostic> {
        let mut entries = Vec::new();
        loop {
            let leading = self.take_comments();
            if matches!(self.peek(), TokenKind::RBrace) {
                self.advance();
                return Ok((entries, leading));
            }
            if matches!(self.peek(), TokenKind::Eof) {
                return Err(self.error_here("unterminated block"));
            }
            let span = self.span();
            let key = self.expect_ident("configuration key")?;
            self.expect(TokenKind::Equals, "`=`")?;
            let value = self.parse_expr()?;
            let trailing = self.take_trailing();
            entries.push(ConfigEntry {
                key,
                value,
                leading,
                trailing,
                span,
            });
        }
    }

    fn parse_model(&mut self, leading: Vec<Comment>, span: Span) -> Result<Model, Diagnostic> {
        self.expect_ident("`model`")?;
        let name = self.expect_ident("model name")?;
        self.expect(TokenKind::LBrace, "`{`")?;
        let (fields, attributes, inner_trailing) = self.parse_fields_and_attributes()?;
        let trailing = self.take_trailing();
        Ok(Model {
            name,
            fields,
            attributes,
            leading,
            inner_trailing,
            trailing,
            span,
        })
    }

    fn parse_view(&mut self, leading: Vec<Comment>, span: Span) -> Result<View, Diagnostic> {
        self.expect_ident("`view`")?;
        let name = self.expect_ident("view name")?;
        self.expect(TokenKind::LBrace, "`{`")?;
        let (fields, attributes, inner_trailing) = self.parse_fields_and_attributes()?;
        let trailing = self.take_trailing();
        Ok(View {
            name,
            fields,
            attributes,
            leading,
            inner_trailing,
            trailing,
            span,
        })
    }

    fn parse_composite(
        &mut self,
        leading: Vec<Comment>,
        span: Span,
    ) -> Result<CompositeType, Diagnostic> {
        self.expect_ident("`type`")?;
        let name = self.expect_ident("type name")?;
        self.expect(TokenKind::LBrace, "`{`")?;
        let (fields, attributes, inner_trailing) = self.parse_fields_and_attributes()?;
        let trailing = self.take_trailing();
        Ok(CompositeType {
            name,
            fields,
            attributes,
            leading,
            inner_trailing,
            trailing,
            span,
        })
    }

    fn parse_fields_and_attributes(&mut self) -> Result<BlockBody, Diagnostic> {
        let mut fields = Vec::new();
        let mut attributes = Vec::new();
        loop {
            let leading = self.take_comments();
            match self.peek() {
                TokenKind::RBrace => {
                    self.advance();
                    return Ok((fields, attributes, leading));
                }
                TokenKind::Eof => return Err(self.error_here("unterminated block")),
                TokenKind::AtAt => {
                    attributes.push(self.parse_attribute(leading)?);
                }
                _ => {
                    fields.push(self.parse_field(leading)?);
                }
            }
        }
    }

    fn parse_field(&mut self, leading: Vec<Comment>) -> Result<Field, Diagnostic> {
        let span = self.span();
        let name = self.expect_ident("field name")?;
        let ty = self.parse_field_type()?;
        let mut attributes = Vec::new();
        while let Some(attr_leading) = self.take_comments_before_at() {
            attributes.push(self.parse_attribute(attr_leading)?);
        }
        let trailing = self.take_trailing();
        Ok(Field {
            name,
            ty,
            attributes,
            leading,
            trailing,
            span,
        })
    }

    fn parse_field_type(&mut self) -> Result<FieldType, Diagnostic> {
        let base = self.expect_ident("field type")?;
        if base == "Unsupported" && matches!(self.peek(), TokenKind::LParen) {
            self.advance();
            if let TokenKind::String(value) = self.peek().clone() {
                self.advance();
                self.expect(TokenKind::RParen, "`)`")?;
                let arity = self.parse_arity()?;
                return Ok(FieldType {
                    base: value,
                    arity,
                    unsupported: true,
                });
            }
            return Err(self.error_here("expected a string inside Unsupported(...)"));
        }
        let arity = self.parse_arity()?;
        Ok(FieldType {
            base,
            arity,
            unsupported: false,
        })
    }

    fn parse_arity(&mut self) -> Result<Arity, Diagnostic> {
        if matches!(self.peek(), TokenKind::Question) {
            self.advance();
            return Ok(Arity::Optional);
        }
        if matches!(self.peek(), TokenKind::LBracket) {
            self.advance();
            self.expect(TokenKind::RBracket, "`]`")?;
            if matches!(self.peek(), TokenKind::Question) {
                self.advance();
                return Ok(Arity::OptionalList);
            }
            return Ok(Arity::List);
        }
        Ok(Arity::Required)
    }

    fn parse_enum(&mut self, leading: Vec<Comment>, span: Span) -> Result<EnumDef, Diagnostic> {
        self.expect_ident("`enum`")?;
        let name = self.expect_ident("enum name")?;
        self.expect(TokenKind::LBrace, "`{`")?;
        let mut variants = Vec::new();
        let mut attributes = Vec::new();
        let inner_trailing;
        loop {
            let variant_leading = self.take_comments();
            match self.peek() {
                TokenKind::RBrace => {
                    self.advance();
                    inner_trailing = variant_leading;
                    break;
                }
                TokenKind::Eof => return Err(self.error_here("unterminated enum")),
                TokenKind::AtAt => {
                    attributes.push(self.parse_attribute(variant_leading)?);
                }
                _ => {
                    let variant_span = self.span();
                    let name = self.expect_ident("enum value")?;
                    let mut variant_attributes = Vec::new();
                    while let Some(attr_leading) = self.take_comments_before_at() {
                        variant_attributes.push(self.parse_attribute(attr_leading)?);
                    }
                    let trailing = self.take_trailing();
                    variants.push(EnumVariant {
                        name,
                        attributes: variant_attributes,
                        leading: variant_leading,
                        trailing,
                        span: variant_span,
                    });
                }
            }
        }
        let trailing = self.take_trailing();
        Ok(EnumDef {
            name,
            variants,
            attributes,
            leading,
            inner_trailing,
            trailing,
            span,
        })
    }

    fn parse_attribute(&mut self, leading: Vec<Comment>) -> Result<Attribute, Diagnostic> {
        let span = self.span();
        let level = match self.peek() {
            TokenKind::AtAt => AttrLevel::Block,
            TokenKind::At => AttrLevel::Field,
            _ => return Err(self.error_here("expected `@` or `@@`")),
        };
        self.advance();
        let mut name = self.expect_ident("attribute name")?;
        while matches!(self.peek(), TokenKind::Dot) {
            self.advance();
            let part = self.expect_ident("attribute name")?;
            name.push('.');
            name.push_str(&part);
        }
        let mut args = Vec::new();
        if matches!(self.peek(), TokenKind::LParen) {
            self.advance();
            if !matches!(self.peek(), TokenKind::RParen) {
                loop {
                    args.push(self.parse_attribute_arg()?);
                    if matches!(self.peek(), TokenKind::Comma) {
                        self.advance();
                        if matches!(self.peek(), TokenKind::RParen) {
                            break;
                        }
                        continue;
                    }
                    break;
                }
            }
            self.expect(TokenKind::RParen, "`)`")?;
        }
        let trailing = self.take_trailing();
        Ok(Attribute {
            name,
            args,
            level,
            leading,
            trailing,
            span,
        })
    }

    fn parse_attribute_arg(&mut self) -> Result<AttributeArg, Diagnostic> {
        if let TokenKind::Ident(name) = self.peek().clone()
            && matches!(self.peek_at(1), TokenKind::Colon)
        {
            self.advance();
            self.advance();
            let value = self.parse_expr()?;
            return Ok(AttributeArg {
                name: Some(name),
                value,
            });
        }
        Ok(AttributeArg {
            name: None,
            value: self.parse_expr()?,
        })
    }

    fn parse_expr(&mut self) -> Result<Expr, Diagnostic> {
        self.expr_depth += 1;
        if self.expr_depth > 64 {
            self.expr_depth -= 1;
            return Err(self.error_here("expression is nested too deeply"));
        }
        let result = self.parse_expr_inner();
        self.expr_depth -= 1;
        result
    }

    fn parse_expr_inner(&mut self) -> Result<Expr, Diagnostic> {
        match self.peek().clone() {
            TokenKind::String(value) => {
                self.advance();
                Ok(Expr::String(value))
            }
            TokenKind::Number(value) => {
                self.advance();
                Ok(Expr::Number(value))
            }
            TokenKind::Ident(value) => {
                self.advance();
                if matches!(self.peek(), TokenKind::LParen) {
                    self.advance();
                    let mut args = Vec::new();
                    if !matches!(self.peek(), TokenKind::RParen) {
                        loop {
                            let arg = if let TokenKind::Ident(name) = self.peek().clone()
                                && matches!(self.peek_at(1), TokenKind::Colon)
                            {
                                self.advance();
                                self.advance();
                                Expr::Named(name, Box::new(self.parse_expr()?))
                            } else {
                                self.parse_expr()?
                            };
                            args.push(arg);
                            if matches!(self.peek(), TokenKind::Comma) {
                                self.advance();
                                if matches!(self.peek(), TokenKind::RParen) {
                                    break;
                                }
                                continue;
                            }
                            break;
                        }
                    }
                    self.expect(TokenKind::RParen, "`)`")?;
                    return Ok(Expr::Func(value, args));
                }
                match value.as_str() {
                    "true" => Ok(Expr::Bool(true)),
                    "false" => Ok(Expr::Bool(false)),
                    _ => Ok(Expr::Ident(value)),
                }
            }
            TokenKind::LBracket => {
                self.advance();
                let mut items = Vec::new();
                if !matches!(self.peek(), TokenKind::RBracket) {
                    loop {
                        items.push(self.parse_expr()?);
                        if matches!(self.peek(), TokenKind::Comma) {
                            self.advance();
                            if matches!(self.peek(), TokenKind::RBracket) {
                                break;
                            }
                            continue;
                        }
                        break;
                    }
                }
                self.expect(TokenKind::RBracket, "`]`")?;
                Ok(Expr::Array(items))
            }
            _ => Err(self.error_here("expected a value")),
        }
    }
}
