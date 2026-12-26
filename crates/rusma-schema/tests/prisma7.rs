//! Prisma 7 schema compatibility tests.

use rusma_schema::{format, format_str, parse_and_validate};

fn realistic_schema() -> &'static str {
    r#"
/// Application schema for Prisma 7 compatibility.
datasource db {
  provider = "postgresql"
}

generator client {
  provider = "prisma-client"
  output   = "../src/generated"
}

/// A user account.
model User {
  id        Int      @id @default(autoincrement())
  /// Public identifier for external references.
  uid       String   @unique @default(uuid(7)) @db.Uuid
  cuid      String   @unique @default(cuid(2))
  nano      String   @unique @default(nanoid(12))
  email     String   @unique @db.VarChar(255)
  name      String?
  role      String   @default("USER")
  tags      String[]
  posts     Post[]
  createdAt DateTime @default(now())
  updatedAt DateTime @updatedAt

  @@index([createdAt(sort: Desc)])
  @@map("users")
}

/// A blog post.
model Post {
  id        Int     @id @default(autoincrement())
  title     String  @db.VarChar(255)
  published Boolean @default(false)
  author    User    @relation(fields: [authorId], references: [id], onDelete: Cascade, onUpdate: Restrict)
  authorId  Int     @map("author_id")
  slug      String
  locale    String

  @@unique([slug, locale])
  @@index([authorId])
  @@map("posts")
}

/// Account roles.
enum Role {
  USER
  ADMIN

  @@map("roles")
}
"#
}

#[test]
fn realistic_prisma7_schema_parses_and_validates() {
    let schema = parse_and_validate(realistic_schema()).expect("realistic Prisma 7 schema");
    assert_eq!(schema.models().count(), 2);
    assert_eq!(schema.enums().count(), 1);

    let user = schema.model("User").expect("User model");
    assert_eq!(user.db_name(), "users");
    assert_eq!(user.id_fields().len(), 1);
    assert!(user.field("id").unwrap().has_attribute("id"));
    assert!(user.field("id").unwrap().has_attribute("default"));
    assert_eq!(
        user.field("id")
            .unwrap()
            .attribute("default")
            .unwrap()
            .args
            .len(),
        1
    );

    let uid = user.field("uid").unwrap();
    assert!(uid.has_attribute("unique"));
    assert!(uid.has_attribute("default"));
    assert!(uid.has_attribute("db.Uuid"));
    assert_eq!(uid.ty.base, "String");
    assert!(uid.leading.iter().any(|comment| comment.doc));
    assert_eq!(uid.attribute("default").unwrap().args.len(), 1);

    let cuid = user.field("cuid").unwrap();
    assert!(cuid.has_attribute("unique"));
    assert!(cuid.has_attribute("default"));
    let nano = user.field("nano").unwrap();
    assert!(nano.has_attribute("unique"));
    assert!(nano.has_attribute("default"));

    let email = user.field("email").unwrap();
    assert!(email.has_attribute("unique"));
    assert!(email.attribute("db.VarChar").is_some());
    let name = user.field("name").unwrap();
    assert!(name.is_optional());
    let tags = user.field("tags").unwrap();
    assert!(tags.is_list());
    assert_eq!(tags.ty.base, "String");
    let posts = user.field("posts").unwrap();
    assert!(posts.is_list());
    assert_eq!(posts.ty.base, "Post");
    assert!(user.attribute("index").is_some());
    assert!(user.attribute("map").is_some());

    let post = schema.model("Post").unwrap();
    assert_eq!(post.db_name(), "posts");
    assert!(post.attribute("unique").is_some());
    let author = post.field("author").unwrap();
    let relation = author.attribute("relation").unwrap();
    assert!(relation.arg_value("onDelete").is_some());
    assert!(relation.arg_value("onUpdate").is_some());
    assert_eq!(post.field("authorId").unwrap().db_name(), "author_id");
    assert!(
        post.field("title")
            .unwrap()
            .attribute("db.VarChar")
            .is_some()
    );

    let role = schema.enum_def("Role").expect("Role enum");
    assert_eq!(role.values().collect::<Vec<_>>(), vec!["USER", "ADMIN"]);
    assert!(user.field("role").unwrap().has_attribute("default"));
}

#[test]
fn realistic_prisma7_schema_formatter_is_idempotent_and_reparses() {
    let schema = parse_and_validate(realistic_schema()).expect("realistic schema");
    let once = format(&schema);
    let reparsed = parse_and_validate(&once).expect("formatted schema must re-parse and validate");
    let twice = format(&reparsed);
    assert_eq!(once, twice);
    assert_eq!(format_str(&once).unwrap(), once);

    assert!(once.contains("/// Application schema for Prisma 7 compatibility."));
    assert!(once.contains("/// A user account."));
    assert!(once.contains("/// Public identifier for external references."));
    assert!(once.contains("@default(uuid(7))"));
    assert!(once.contains("@default(cuid(2))"));
    assert!(once.contains("@default(nanoid(12))"));
    assert!(once.contains("@db.VarChar(255)"));
    assert!(once.contains("@db.Uuid"));
    assert!(once.contains("@@index([createdAt(sort: Desc)])"));
    assert!(once.contains("@map(\"author_id\")"));
    assert!(once.contains("@@map(\"users\")"));
    assert!(once.contains("@@map(\"posts\")"));
    assert!(once.contains("@@map(\"roles\")"));
    assert!(once.contains("onDelete: Cascade"));
    assert!(once.contains("onUpdate: Restrict"));
}

#[test]
fn named_relations_validate_while_duplicate_names_are_rejected() {
    let valid = r#"
datasource db { provider = "postgresql" }
model User {
  id        Int    @id
  authored  Post[] @relation("Author")
  edited    Post[] @relation("Editor")
}
model Post {
  id       Int  @id
  authorId Int
  editorId Int
  author   User @relation("Author", fields: [authorId], references: [id])
  editor   User @relation("Editor", fields: [editorId], references: [id])
}
"#;
    assert!(parse_and_validate(valid).is_ok());

    let duplicate = valid.replace(r#""Editor""#, r#""Author""#);
    let diagnostics = parse_and_validate(&duplicate).expect_err("duplicate names");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "RUS0142"),
        "{diagnostics:?}"
    );

    let duplicate_inverse = r#"
datasource db { provider = "postgresql" }
model User {
  id      Int    @id
  first   Post[] @relation("Author")
  second  Post[] @relation("Author")
}
model Post {
  id       Int  @id
  authorId Int
  author   User @relation("Author", fields: [authorId], references: [id])
}
"#;
    let diagnostics = parse_and_validate(duplicate_inverse).expect_err("duplicate inverse names");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "RUS0142"),
        "{diagnostics:?}"
    );
}

#[test]
fn invalid_prisma_is_rejected_with_diagnostic_codes() {
    let cases = [
        (
            "duplicate field",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id
  id Int
}
"#,
            "RUS0103",
        ),
        (
            "unknown field attribute",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id @bogus
}
"#,
            "RUS0105",
        ),
        (
            "unknown model attribute",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id

  @@bogus([id])
}
"#,
            "RUS0131",
        ),
        (
            "missing unique criterion",
            r#"
datasource db { provider = "postgresql" }
model A {
  name String
}
"#,
            "RUS0129",
        ),
        (
            "sqlite enum",
            r#"
datasource db { provider = "sqlite" }
enum Role {
  USER
  ADMIN
}
model A {
  id   Int  @id
  role Role
}
"#,
            "RUS0112",
        ),
        (
            "postgresql native enum",
            r#"
datasource db { provider = "postgresql" }
enum Role {
  USER
  ADMIN
}
model A {
  id   Int  @id
  role Role
}
"#,
            "RUS0112",
        ),
        (
            "postgresql date native type",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int      @id
  day  DateTime @db.Date
}
"#,
            "RUS0143",
        ),
        (
            "empty native type",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id
  x  String @db.
}
"#,
            "RUS0010",
        ),
        (
            "autoincrement on non-primary field",
            r#"
datasource db { provider = "postgresql" }
model A {
  id    Int @id
  count Int @default(autoincrement())
}
"#,
            "RUS0117",
        ),
        (
            "autoincrement with composite primary key",
            r#"
datasource db { provider = "postgresql" }
model A {
  id    Int @default(autoincrement())
  other Int
  @@id([id, other])
}
"#,
            "RUS0117",
        ),
        (
            "cuid on Uuid",
            r#"
datasource db { provider = "postgresql" }
model A {
  id String @id @default(cuid()) @db.Uuid
}
"#,
            "RUS0117",
        ),
        (
            "ambiguous unnamed relations",
            r#"
datasource db { provider = "postgresql" }
model User {
  id   Int    @id
  a    Post[] @relation("A")
  b    Post[] @relation("B")
}
model Post {
  id       Int  @id
  authorId Int
  editorId Int
  author   User @relation(fields: [authorId], references: [id])
  editor   User @relation(fields: [editorId], references: [id])
}
"#,
            "RUS0142",
        ),
        (
            "sqlite scalar list",
            r#"
datasource db { provider = "sqlite" }
model A {
  id   Int      @id
  tags String[]
}
"#,
            "RUS0111",
        ),
        (
            "field ignore",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int    @id
  note String @ignore
}
"#,
            "RUS0140",
        ),
        (
            "model ignore",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id

  @@ignore
}
"#,
            "RUS0141",
        ),
        (
            "two field primary keys",
            r#"
datasource db { provider = "postgresql" }
model A {
  id  Int @id
  id2 Int @id
}
"#,
            "RUS0144",
        ),
        (
            "field and block primary key",
            r#"
datasource db { provider = "postgresql" }
model A {
  id  Int @id
  id2 Int

  @@id([id2])
}
"#,
            "RUS0144",
        ),
        (
            "two block primary keys",
            r#"
datasource db { provider = "postgresql" }
model A {
  id  Int
  id2 Int

  @@id([id])
  @@id([id2])
}
"#,
            "RUS0144",
        ),
        (
            "unique on relation field",
            r#"
datasource db { provider = "postgresql" }
model User {
  id    Int    @id
  post  Post   @unique
  postId Int
}
model Post {
  id       Int  @id
  user     User @relation(fields: [postId], references: [id])
  userId   Int
}
"#,
            "RUS0145",
        ),
        (
            "unique on scalar list",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int      @id
  tags String[] @unique
}
"#,
            "RUS0146",
        ),
        (
            "block unique on list",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int      @id
  tags String[]

  @@unique([tags])
}
"#,
            "RUS0146",
        ),
        (
            "block id includes optional field",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int @id
  code Int?

  @@id([id, code])
}
"#,
            "RUS0147",
        ),
        (
            "empty unique block",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id

  @@unique([])
}
"#,
            "RUS0148",
        ),
        (
            "duplicate field in unique block",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int    @id
  code String

  @@unique([code, code])
}
"#,
            "RUS0149",
        ),
        (
            "field and block unique overlap",
            r#"
datasource db { provider = "postgresql" }
model A {
  id    Int    @id
  email String @unique

  @@unique([email])
}
"#,
            "RUS0150",
        ),
        (
            "duplicate unique constraint name",
            r#"
datasource db { provider = "postgresql" }
model A {
  id  Int    @id
  a   String
  b   String

  @@unique([a], name: "same")
  @@unique([b], name: "same")
}
"#,
            "RUS0151",
        ),
        (
            "unknown datasource key",
            r#"
datasource db {
  provider = "postgresql"
  schema   = "public"
}
model A {
  id Int @id
}
"#,
            "RUS0152",
        ),
        (
            "model schema attribute",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id

  @@schema("public")
}
"#,
            "RUS0153",
        ),
        (
            "fulltext attribute",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int    @id
  body String

  @@fulltext([body])
}
"#,
            "RUS0153",
        ),
        (
            "hash index type",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int    @id
  name String

  @@index([name], type: Hash)
}
"#,
            "RUS0154",
        ),
        (
            "raw index operator class",
            r#"
datasource db { provider = "postgresql" }
model A {
  id   Int    @id
  name String

  @@index([name(ops: raw("text_ops"))])
}
"#,
            "RUS0154",
        ),
        (
            "numeric map name",
            r#"
datasource db { provider = "postgresql" }
model A {
  id Int @id

  @@map(123)
}
"#,
            "RUS0108",
        ),
        (
            "unknown relation argument",
            r#"
datasource db { provider = "postgresql" }
model User {
  id   Int    @id
  post Post[]
}
model Post {
  id       Int  @id
  authorId Int
  author   User @relation(fields: [authorId], references: [id], bogus: 1)
}
"#,
            "RUS0154",
        ),
        (
            "one-sided list relation",
            r#"
datasource db { provider = "postgresql" }
model User {
  id    Int    @id
  posts Post[]
}
model Post {
  id Int @id
}
"#,
            "RUS0142",
        ),
        (
            "mismatched relation names",
            r#"
datasource db { provider = "postgresql" }
model User {
  id   Int    @id
  post Post[] @relation("Left")
}
model Post {
  id       Int  @id
  authorId Int
  author   User @relation("Right", fields: [authorId], references: [id])
}
"#,
            "RUS0142",
        ),
        (
            "emulated relations",
            r#"
datasource db {
  provider     = "postgresql"
  relationMode = "prisma"
}
model A {
  id Int @id
}
"#,
            "RUS0155",
        ),
        (
            "datasource extensions",
            r#"
datasource db {
  provider   = "postgresql"
  extensions = [pg_trgm]
}
model A {
  id Int @id
}
"#,
            "RUS0156",
        ),
        (
            "implicit many-to-many",
            r#"
datasource db { provider = "postgresql" }
model Post {
  id   Int    @id
  tags Tag[]
}
model Tag {
  id    Int    @id
  posts Post[]
}
"#,
            "RUS0157",
        ),
    ];

    for (label, input, expected) in cases {
        let diagnostics = parse_and_validate(input)
            .err()
            .unwrap_or_else(|| panic!("{label}: expected an error"));
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == expected),
            "{label}: expected {expected}, got {diagnostics:?}"
        );
        assert!(
            diagnostics
                .iter()
                .all(|diagnostic| diagnostic.code.starts_with("RUS")
                    && diagnostic.code.len() == 7
                    && diagnostic.code[3..].chars().all(|ch| ch.is_ascii_digit())),
            "{label}: diagnostics must use RUSxxxx codes: {diagnostics:?}"
        );
    }
}

#[test]
fn datasource_relation_mode_and_implicit_many_to_many_messages() {
    let schema = parse_and_validate(
        r#"
datasource db {
  provider     = "sqlite"
  relationMode = "foreignKeys"
}
model A {
  id Int @id
}
"#,
    )
    .expect("relationMode = foreignKeys is the default");
    assert!(format(&schema).contains("relationMode = \"foreignKeys\""));

    let cases = [
        (
            "relationMode = prisma",
            r#"
datasource db {
  provider     = "postgresql"
  relationMode = "prisma"
}
model A { id Int @id }
"#,
            "RUS0155",
            "not supported",
        ),
        (
            "invalid relationMode",
            r#"
datasource db {
  provider     = "postgresql"
  relationMode = "bogus"
}
model A { id Int @id }
"#,
            "RUS0155",
            "unsupported relationMode",
        ),
        (
            "extensions",
            r#"
datasource db {
  provider   = "postgresql"
  extensions = [pg_trgm]
}
model A { id Int @id }
"#,
            "RUS0156",
            "extensions",
        ),
        (
            "implicit many-to-many",
            r#"
datasource db { provider = "postgresql" }
model Post {
  id   Int    @id
  tags Tag[]
}
model Tag {
  id    Int    @id
  posts Post[]
}
"#,
            "RUS0157",
            "implicit many-to-many",
        ),
    ];
    for (label, input, expected_code, needle) in cases {
        let diagnostics = parse_and_validate(input)
            .err()
            .unwrap_or_else(|| panic!("{label}: expected diagnostics"));
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == expected_code
                    && diagnostic.message.contains(needle)),
            "{label}: expected {expected_code} containing `{needle}`, got {diagnostics:?}"
        );
    }

    let diagnostics = parse_and_validate(
        r#"
datasource db {
  provider = "postgresql"
  schema   = "public"
}
model A { id Int @id }
"#,
    )
    .expect_err("unknown key");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "RUS0152"
                && diagnostic.message.contains("relationMode")
                && diagnostic.message.contains("extensions")),
        "{diagnostics:?}"
    );
}
