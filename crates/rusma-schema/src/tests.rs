use super::*;

fn sample_schema() -> &'static str {
    r#"
// A database for the test suite.
datasource db {
  provider = "postgresql"
}

generator client {
  provider = "prisma-client"
  output   = "../src/generated"
}

/// A user of the application.
model User {
  id        Int      @id @default(autoincrement())
  email     String   @unique
  name      String?
  role      String   @default("USER")
  posts     Post[]
  createdAt DateTime @default(now())
  updatedAt DateTime @updatedAt
}

model Post {
  id       Int     @id @default(autoincrement())
  title    String
  content  String?
  author   User    @relation(fields: [authorId], references: [id], onDelete: Cascade)
  authorId Int

  @@index([authorId])
}

enum Role {
  USER
  ADMIN
}
"#
}

#[test]
fn parses_models_enums_and_relations() {
    let schema = parse_and_validate(sample_schema()).expect("schema should parse");
    assert_eq!(schema.models().count(), 2);
    let user = schema.model("User").unwrap();
    assert_eq!(user.fields.len(), 7);
    assert_eq!(user.field("email").unwrap().ty.base, "String");
    assert!(user.field("name").unwrap().is_optional());
    assert_eq!(user.field("posts").unwrap().ty.arity, Arity::List);
    let post = schema.model("Post").unwrap();
    let relation = post.field("author").unwrap().attribute("relation").unwrap();
    assert_eq!(
        relation.arg_value("onDelete"),
        Some(&Expr::Ident("Cascade".into()))
    );
    assert_eq!(post.field("title").unwrap().ty.base, "String");
}

#[test]
fn formatter_is_idempotent() {
    let schema = parse(sample_schema()).unwrap();
    let once = format(&schema);
    let twice = format(&parse(&once).unwrap());
    assert_eq!(once, twice);
    assert!(once.contains("model User {"));
    assert!(once.contains("  id        Int      @id @default(autoincrement())"));
    assert!(once.contains("  @@index([authorId])"));
}

#[test]
fn formatter_normalizes_spacing_and_alignment() {
    let input = r#"datasource db { provider="sqlite" }

model Todo{
id Int @id @default(autoincrement())
title String
done Boolean @default(false)
}"#;
    let output = format_str(input).unwrap();
    assert_eq!(
        output,
        "datasource db {\n  provider = \"sqlite\"\n}\n\nmodel Todo {\n  id    Int     @id @default(autoincrement())\n  title String\n  done  Boolean @default(false)\n}\n"
    );
}

#[test]
fn preserves_doc_and_line_comments() {
    let input = r#"
datasource db { provider = "postgresql" }

/// Model docs
model Note {
  // the primary key
  id Int @id
  /// field docs
  body String
}
"#;
    let output = format_str(input).unwrap();
    assert!(output.contains("/// Model docs"));
    assert!(output.contains("  // the primary key"));
    assert!(output.contains("  /// field docs"));
}

#[test]
fn rejects_unknown_types() {
    let input = r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id
  value Missing
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(diagnostics.iter().any(|d| d.code == "RUS0114"));
}

#[test]
fn rejects_missing_unique_criterion() {
    let input = r#"
datasource db { provider = "postgresql" }
model A {
  name String
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(diagnostics.iter().any(|d| d.code == "RUS0129"));
}

#[test]
fn rejects_broken_relation() {
    let input = r#"
datasource db { provider = "postgresql" }
model User {
  id    Int    @id
  posts Post[]
}
model Post {
  id     Int  @id
  author User @relation(fields: [missing], references: [id])
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(diagnostics.iter().any(|d| d.code == "RUS0122"));
}

#[test]
fn accepts_enums_on_both_providers() {
    let input = r#"
datasource db { provider = "sqlite" }
enum Role {
  USER
  ADMIN @map("admin")
}
model User {
  id   Int  @id
  role Role @default(USER)
}
"#;
    let schema = parse_and_validate(input).expect("SQLite enums map to TEXT");
    let role = schema.enum_def("Role").expect("enum");
    assert_eq!(role.db_name(), "Role");
    assert_eq!(role.variants[1].db_name(), "admin");

    let postgres = r#"
datasource db { provider = "postgresql" }
model Item {
  id  Int      @id
  day DateTime @db.Date
  at  DateTime @db.Time
}
"#;
    parse_and_validate(postgres).expect("PostgreSQL date and time");
}

#[test]
fn rejects_enum_defaults_that_are_not_labels() {
    let input = r#"
datasource db { provider = "postgresql" }
enum Role {
  USER
  ADMIN @map("admin")
}
model User {
  id   Int  @id
  role Role @default(BOGUS)
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(
        diagnostics.iter().any(|d| d.code == "RUS0117"),
        "{diagnostics:?}"
    );
}

#[test]
fn rejects_enum_lists() {
    let input = r#"
datasource db { provider = "postgresql" }
enum Role {
  USER
  ADMIN
}
model User {
  id    Int    @id
  roles Role[]
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(
        diagnostics.iter().any(|d| d.code == "RUS0112"),
        "{diagnostics:?}"
    );
}

#[test]
fn accepts_cuid_nanoid_and_uuid_defaults() {
    let input = r#"
datasource db { provider = "postgresql" }
model Item {
  id    String @id @default(cuid())
  id2   String @default(cuid(2))
  id3   String @default(nanoid())
  id4   String @default(nanoid(12))
  id5   String @default(uuid())
}
"#;
    let schema = parse_and_validate(input).unwrap();
    let item = schema.model("Item").unwrap();
    assert!(item.field("id").unwrap().has_attribute("default"));
}

#[test]
fn reports_parse_errors_with_position() {
    let input = "model User {\n  id Int @id\n";
    let error = parse(input).unwrap_err();
    assert!(error.line >= 2);
    assert_eq!(error.code, "RUS0010");
}

#[test]
fn rejects_duplicate_fields() {
    let input = r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id
  id Int
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(diagnostics.iter().any(|d| d.code == "RUS0103"));
}

#[test]
fn formats_native_types_and_arrays() {
    let input = r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id
  tags String[] @db.VarChar(64)
}
"#;
    let output = format_str(input).unwrap();
    assert!(output.contains("tags String[] @db.VarChar(64)"));
}

#[test]
fn rejects_postgres_native_type_on_sqlite_when_unknown() {
    let input = r#"
datasource db { provider = "sqlite" }
model A {
  id Int @id
  value String @db.Citext
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(diagnostics.iter().any(|d| d.code == "RUS0109"));
}

#[test]
fn rejects_invalid_escapes_and_exponents() {
    assert!(
        crate::parse(
            r#"generator g {
  provider = "\q"
}
"#
        )
        .is_err()
    );
    assert!(crate::parse("generator g {\n  n = 1e\n}\n").is_err());
}

#[test]
fn rejects_relation_optionality_mismatch() {
    let input = r#"
datasource db {
  provider = "sqlite"
}
model User {
  id    Int    @id
  posts Post[]
}
model Post {
  id       Int   @id
  author   User? @relation(fields: [authorId], references: [id])
  authorId Int
}
"#;
    let diagnostics = parse_and_validate(input).unwrap_err();
    assert!(
        diagnostics.iter().any(|d| d.code == "RUS0129"),
        "{diagnostics:?}"
    );
}

#[test]
fn parses_index_field_sort_arguments() {
    let input = r#"
datasource db {
  provider = "postgresql"
}
model A {
  id Int @id
  createdAt DateTime
  @@index([createdAt(sort: Desc)])
}
"#;
    let output = crate::format_str(input).unwrap();
    assert!(
        output.contains("@@index([createdAt(sort: Desc)])"),
        "{output}"
    );
    assert_eq!(crate::format_str(&output).unwrap(), output);

    let unsupported = input.replace(
        "@@index([createdAt(sort: Desc)])",
        "@@index([createdAt], ops: raw(\"gin_trgm_ops\"))",
    );
    let diagnostics = parse_and_validate(&unsupported).unwrap_err();
    assert!(
        diagnostics.iter().any(|d| d.code == "RUS0154"),
        "{diagnostics:?}"
    );
}

#[test]
fn keeps_comments_before_closing_braces_and_at_eof() {
    let input = r#"datasource db {
  provider = "sqlite"
}

model A {
  id Int @id
  // inside the block
}
// end of file
"#;
    let output = crate::format_str(input).unwrap();
    assert!(output.contains("  // inside the block"), "{output}");
    assert!(output.contains("// end of file"), "{output}");
    assert_eq!(crate::format_str(&output).unwrap(), output);
}

#[test]
fn keeps_comments_between_a_field_and_its_attribute() {
    let input = r#"datasource db {
  provider = "sqlite"
}

model A {
  id Int
  // attribute note
  @id
}
"#;
    let output = crate::format_str(input).unwrap();
    assert!(output.contains("  // attribute note"), "{output}");
    assert!(output.contains("id Int @id"), "{output}");
    assert_eq!(crate::format_str(&output).unwrap(), output);
}
