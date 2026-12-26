//! AST for the Prisma schema language.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub line: usize,
    pub col: usize,
}

impl Span {
    pub fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub doc: bool,
    pub text: String,
}

impl Comment {
    pub fn new(doc: bool, text: impl Into<String>) -> Self {
        Self {
            doc,
            text: text.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Schema {
    pub items: Vec<Item>,
    pub trailing: Vec<Comment>,
}

impl Schema {
    pub fn models(&self) -> impl Iterator<Item = &Model> {
        self.items.iter().filter_map(|item| match item {
            Item::Model(model) => Some(model),
            _ => None,
        })
    }

    pub fn enums(&self) -> impl Iterator<Item = &EnumDef> {
        self.items.iter().filter_map(|item| match item {
            Item::Enum(en) => Some(en),
            _ => None,
        })
    }

    pub fn model(&self, name: &str) -> Option<&Model> {
        self.models().find(|model| model.name == name)
    }

    pub fn enum_def(&self, name: &str) -> Option<&EnumDef> {
        self.enums().find(|en| en.name == name)
    }

    pub fn datasource(&self) -> Option<&Datasource> {
        self.items.iter().find_map(|item| match item {
            Item::Datasource(ds) => Some(ds),
            _ => None,
        })
    }

    pub fn provider(&self) -> Option<Provider> {
        self.datasource()
            .and_then(|ds| ds.entry("provider"))
            .and_then(|entry| match &entry.value {
                Expr::String(value) => Provider::parse(value),
                _ => None,
            })
    }
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Item {
    Datasource(Datasource),
    Generator(Generator),
    Model(Model),
    Enum(EnumDef),
    View(View),
    Composite(CompositeType),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Datasource {
    pub name: String,
    pub entries: Vec<ConfigEntry>,
    pub leading: Vec<Comment>,
    pub inner_trailing: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

impl Datasource {
    pub fn entry(&self, key: &str) -> Option<&ConfigEntry> {
        self.entries.iter().find(|entry| entry.key == key)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Generator {
    pub name: String,
    pub entries: Vec<ConfigEntry>,
    pub leading: Vec<Comment>,
    pub inner_trailing: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ConfigEntry {
    pub key: String,
    pub value: Expr,
    pub leading: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub name: String,
    pub fields: Vec<Field>,
    pub attributes: Vec<Attribute>,
    pub leading: Vec<Comment>,
    pub inner_trailing: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

impl Model {
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|field| field.name == name)
    }

    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attributes.iter().find(|attr| attr.name == name)
    }

    pub fn mapped_name(&self) -> &str {
        self.attribute("map")
            .and_then(Attribute::first_string)
            .unwrap_or(&self.name)
    }

    pub fn db_name(&self) -> &str {
        self.mapped_name()
    }

    pub fn id_fields(&self) -> Vec<&Field> {
        let mut fields: Vec<&Field> = self
            .fields
            .iter()
            .filter(|field| field.has_attribute("id"))
            .collect();
        if fields.is_empty()
            && let Some(attr) = self.attribute("id")
            && let Some(Expr::Array(items)) = attr.fields_arg()
        {
            for item in items {
                if let Expr::Ident(name) = item
                    && let Some(field) = self.field(name)
                {
                    fields.push(field);
                }
            }
        }
        fields
    }

    pub fn unique_criteria(&self) -> Vec<Vec<&Field>> {
        let mut out = Vec::new();
        for field in &self.fields {
            if field.has_attribute("unique") || field.has_attribute("id") {
                out.push(vec![field]);
            }
        }
        if let Some(attr) = self.attribute("id")
            && let Some(Expr::Array(items)) = attr.fields_arg()
        {
            let fields: Vec<&Field> = items
                .iter()
                .filter_map(|item| match item {
                    Expr::Ident(name) => self.field(name),
                    _ => None,
                })
                .collect();
            if !fields.is_empty() {
                out.push(fields);
            }
        }
        for attr in self.attributes.iter().filter(|attr| attr.name == "unique") {
            if let Some(Expr::Array(items)) = attr.fields_arg() {
                let fields: Vec<&Field> = items
                    .iter()
                    .filter_map(|item| match item {
                        Expr::Ident(name) => self.field(name),
                        _ => None,
                    })
                    .collect();
                if !fields.is_empty() {
                    out.push(fields);
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub ty: FieldType,
    pub attributes: Vec<Attribute>,
    pub leading: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

impl Field {
    pub fn has_attribute(&self, name: &str) -> bool {
        self.attributes.iter().any(|attr| attr.name == name)
    }

    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attributes.iter().find(|attr| attr.name == name)
    }

    pub fn mapped_name(&self) -> &str {
        self.attribute("map")
            .and_then(Attribute::first_string)
            .unwrap_or(&self.name)
    }

    pub fn db_name(&self) -> &str {
        self.mapped_name()
    }

    pub fn is_optional(&self) -> bool {
        matches!(self.ty.arity, Arity::Optional | Arity::OptionalList)
    }

    pub fn is_list(&self) -> bool {
        matches!(self.ty.arity, Arity::List | Arity::OptionalList)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldType {
    pub base: String,
    pub arity: Arity,
    pub unsupported: bool,
}

impl FieldType {
    pub fn new(base: impl Into<String>, arity: Arity) -> Self {
        Self {
            base: base.into(),
            arity,
            unsupported: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Arity {
    Required,
    Optional,
    List,
    OptionalList,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumDef {
    pub name: String,
    pub variants: Vec<EnumVariant>,
    pub attributes: Vec<Attribute>,
    pub leading: Vec<Comment>,
    pub inner_trailing: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

impl EnumDef {
    pub fn values(&self) -> impl Iterator<Item = &str> {
        self.variants.iter().map(|variant| variant.name.as_str())
    }

    /// Database type name, from `@@map` or the enum name.
    pub fn db_name(&self) -> &str {
        self.attribute("map")
            .and_then(Attribute::first_string)
            .unwrap_or(&self.name)
    }

    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attributes.iter().find(|attr| attr.name == name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct EnumVariant {
    pub name: String,
    pub attributes: Vec<Attribute>,
    pub leading: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

impl EnumVariant {
    /// Database label, from `@map` or the variant name.
    pub fn db_name(&self) -> &str {
        self.attribute("map")
            .and_then(Attribute::first_string)
            .unwrap_or(&self.name)
    }

    pub fn attribute(&self, name: &str) -> Option<&Attribute> {
        self.attributes.iter().find(|attr| attr.name == name)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub name: String,
    pub fields: Vec<Field>,
    pub attributes: Vec<Attribute>,
    pub leading: Vec<Comment>,
    pub inner_trailing: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompositeType {
    pub name: String,
    pub fields: Vec<Field>,
    pub attributes: Vec<Attribute>,
    pub leading: Vec<Comment>,
    pub inner_trailing: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Attribute {
    pub name: String,
    pub args: Vec<AttributeArg>,
    pub level: AttrLevel,
    pub leading: Vec<Comment>,
    pub trailing: Option<Comment>,
    pub span: Span,
}

impl Attribute {
    pub fn first_string(&self) -> Option<&str> {
        match self.args.first().map(|arg| &arg.value) {
            Some(Expr::String(value)) => Some(value),
            _ => None,
        }
    }

    pub fn arg_value(&self, name: &str) -> Option<&Expr> {
        self.args
            .iter()
            .find(|arg| arg.name.as_deref() == Some(name))
            .map(|arg| &arg.value)
    }

    /// `fields` is positional in `@@id`, `@@unique` and `@@index`.
    pub fn fields_arg(&self) -> Option<&Expr> {
        self.arg_value("fields").or_else(|| {
            self.args
                .iter()
                .find(|arg| arg.name.is_none())
                .map(|arg| &arg.value)
        })
    }

    /// Relation name from `@relation("Name", ...)` or `@relation(name: "Name", ...)`.
    pub fn relation_name(&self) -> Option<&str> {
        match self.args.first().map(|arg| &arg.value) {
            Some(Expr::String(value)) => Some(value),
            _ => match self.arg_value("name") {
                Some(Expr::String(value)) => Some(value),
                _ => None,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttributeArg {
    pub name: Option<String>,
    pub value: Expr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum AttrLevel {
    Field,
    Block,
}

#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Expr {
    String(String),
    Number(String),
    Bool(bool),
    Ident(String),
    Func(String, Vec<Expr>),
    Named(String, Box<Expr>),
    Array(Vec<Expr>),
}

impl Expr {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Expr::String(value) | Expr::Ident(value) | Expr::Number(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Expr::Number(value) => value.parse().ok(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Provider {
    Postgresql,
    Sqlite,
}

impl Provider {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "postgresql" | "postgres" => Some(Self::Postgresql),
            "sqlite" => Some(Self::Sqlite),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Postgresql => "postgresql",
            Self::Sqlite => "sqlite",
        }
    }
}

/// Scalar types defined by Prisma. `Uuid` is a Rusma extension.
pub const SCALAR_TYPES: &[&str] = &[
    "String", "Boolean", "Int", "BigInt", "Float", "Decimal", "DateTime", "Json", "Bytes", "Uuid",
];

pub fn is_scalar(name: &str) -> bool {
    SCALAR_TYPES.contains(&name)
}

#[derive(Debug, Clone, Default)]
pub struct TypeIndex {
    pub models: HashMap<String, usize>,
    pub enums: HashMap<String, usize>,
    pub views: HashMap<String, usize>,
    pub composites: HashMap<String, usize>,
}

impl TypeIndex {
    pub fn build(schema: &Schema) -> Self {
        let mut index = Self::default();
        for (position, item) in schema.items.iter().enumerate() {
            match item {
                Item::Model(model) => {
                    index.models.insert(model.name.clone(), position);
                }
                Item::Enum(en) => {
                    index.enums.insert(en.name.clone(), position);
                }
                Item::View(view) => {
                    index.views.insert(view.name.clone(), position);
                }
                Item::Composite(composite) => {
                    index.composites.insert(composite.name.clone(), position);
                }
                _ => {}
            }
        }
        index
    }

    pub fn is_model(&self, name: &str) -> bool {
        self.models.contains_key(name)
    }

    pub fn is_enum(&self, name: &str) -> bool {
        self.enums.contains_key(name)
    }

    pub fn is_composite(&self, name: &str) -> bool {
        self.composites.contains_key(name)
    }
}
