# Rusma

A Rust ORM that keeps Prisma's developer experience. `schema.prisma` stays the single source of truth, a CLI generates the Rust types and client, and the runtime runs on sqlx.

This file is the design note and working agreement for anyone building Rusma, human or agent. It separates what is decided from what is still open.

## Decisions

| Area | Decision | Notes |
|---|---|---|
| Schema | Use `schema.prisma` as-is | Prisma 7.10 grammar only. Prisma 6 syntax is rejected |
| Databases (v1) | SQLite and PostgreSQL | MySQL and the rest come later |
| Code generation | `rusma generate` writes `.rs` files into `src/rusma/` | No proc-macro code generation |
| Runtime | sqlx 0.9 underneath | Wrapped in Rusma's own traits so it can be replaced |
| Toolchain | One `rusma` binary | No Node, no Prisma CLI required |
| License | MIT OR Apache-2.0 | Intended for crates.io |
| Prior art | Do not adopt Prax ORM | Custom `.prax` format, macro DSL, proc-macro generation |

### Why not Prax ORM

Checked Prax 0.14.0 in December 2026.

- The schema is a custom `prax/schema.prax` format. Prisma schemas go through a one-way `prax-import` conversion. `schema.prisma` cannot be used directly.
- The query API is a macro DSL: `client.user().find_many().where_(user::email::contains("x"))`. It does not resemble Prisma's `where: { email: { contains: "x" } }`.
- Code generation is proc-macro centered. The CLI also generates code, but the approach conflicts with the chosen direction.
- The workspace spans 875 files and claims more than ten database backends, which is far broader than the v1 scope.
- `cargo build -p prax-orm-cli` fails at commit `e9fd7c9` with `E0599: no variant named Unix for tokio_postgres::config::Host`. Building the CLI also pulls DuckDB, actix, and aws-lc into the dependency graph.

`prisma-client-rust` stopped at Prisma 4.8 and is unmaintained.

## Goals

- Drop an existing Prisma `schema.prisma` into a project and have it work. The Prisma LSP must read the same file Rusma reads.
- A query API close to Prisma Client: typed per-model inputs and `include` for relations.
- Faster than SeaORM in query overhead, memory use, and binary size.
- No hand-written model definitions. Change the schema, run `rusma generate`.
- One binary covers init, generate, fmt, check, migrate, and db pull.

## Non-goals for v1

- MongoDB, MySQL, SQL Server, CockroachDB.
- Compatibility with Prisma's JS runtime or query engine.
- Prisma Accelerate and Prisma Postgres specific features.
- The full Prisma Client surface. `groupBy`, `aggregate`, and `select` with a changed result type come after v1.
- A new LSP server. Keep using the existing Prisma extension for schema editing.
- GUI, admin UI, seed runner.

## Architecture

```
rusma/
├── Cargo.toml                  # workspace
├── crates/
│   ├── rusma/                  # facade and runtime: Client, execution, transactions, raw SQL
│   ├── rusma-schema/           # lexer, parser, AST, formatter, validation, import
│   ├── rusma-sql/              # dialect SQL generation, type mapping, diff
│   ├── rusma-codegen/          # AST to Rust code
│   └── rusma-cli/              # the `rusma` binary
├── prisma/
│   └── schema.prisma           # used by the example project and integration tests
├── tests/fixtures/schema/      # Prisma-format golden files
└── benches/
```

Dependency direction: `rusma-cli → rusma-codegen → rusma-schema`, and `rusma-cli → rusma → rusma-sql`. Generated code depends only on `rusma`.

### Runtime

- `rusma` owns a `PgPool` or `SqlitePool` internally. sqlx types do not leak into the public API.
- A `Dialect` trait handles SQL construction and placeholders (`$1` vs `?`).
- Generated code embeds table names, column names, and SELECT lists as `const` values. No schema parsing at runtime.
- Prepared statements use sqlx's statement cache. Repeated queries do not re-parse SQL.
- A query allocates one `String` and one `Vec<SqlParam>` in the common path. Avoid intermediate `Vec<String>`.

## Schema

### Location and configuration

- Default schema path is `prisma/schema.prisma`. Do not move it away from where the Prisma LSP looks.
- `--schema` and the `RUSMA_SCHEMA` environment variable override it.
- `DATABASE_URL` is the default connection URL. `rusma.toml` wins when present.
- Do not read `prisma.config.ts`. Evaluating TypeScript would break the single-binary premise.
- Skip Prisma `generator` blocks. Accept both `prisma-client` and `prisma-client-js` providers. Ignore `output`; it points at generated TypeScript.
- Rusma's generator settings live in `rusma.toml`.

```toml
# rusma.toml
schema = "prisma/schema.prisma"

[generate]
out = "src/rusma"
serde = true

[database]
url = "${DATABASE_URL}"
shadow_url = "${SHADOW_DATABASE_URL}"   # optional, for `migrate dev` on PostgreSQL
```

### Accepted grammar

Prisma 7.10 syntax:

- `datasource`, `generator`, `model`, `enum`, `view`, and `type` (PostgreSQL composite types).
- `@id`, `@@id`, `@unique`, `@@unique`, `@default`, `@relation`, `@map`, `@@map`, `@@index`, `@@ignore`, `@updatedAt`.
- Referential actions: `Cascade`, `Restrict`, `NoAction`, `SetNull`, `SetDefault`.
- Native types such as `@db.VarChar(255)`. Accept what has meaning for PostgreSQL and SQLite. Report the rest as diagnostics.
- `///` doc comments and `//` line comments. Both survive formatting.
- Single-file schemas only in v1. Reject a directory with a clear error; multi-file schemas come later.

Prisma 7 deprecates `url`, `directUrl`, and `shadowDatabaseUrl` in `datasource` and moves them to `prisma.config.ts`. Rusma must work when `datasource` has no `url`. If `url` is present, accept it, but prefer `rusma.toml` and `DATABASE_URL`.

### Diagnostics

- Separate syntax errors from semantic errors. Always report `file:line:col` and a `RUSxxxx` code.
- Detect unknown attributes, undefined types, missing `@id`, mismatched relation `fields` and `references`, duplicate model names, and native types that do not fit the provider.
- Never silently drop an unsupported feature. Return an error.

## Generated code

### Naming

- Model names stay PascalCase: `User`, `Post`.
- Field names become snake_case: `createdAt` becomes `created_at`.
- The database column name comes from `@map` when present, otherwise the original field name. SQL uses that name.
- Enum variants keep the Prisma values. Sanitize only when a value contains a hyphen or starts with a digit, and keep the original with `#[serde(rename = "...")]`.

### Types

| Prisma | Rust |
|---|---|
| `String` | `String` |
| `Int` | `i32` |
| `BigInt` | `i64` |
| `Float` | `f64` |
| `Decimal` | `rust_decimal::Decimal` |
| `Boolean` | `bool` |
| `DateTime` | `chrono::DateTime<chrono::Utc>` |
| `Json` | `serde_json::Value` |
| `Bytes` | `Vec<u8>` |
| `Uuid` | `uuid::Uuid` |
| enum | generated enum |
| `T?` | `Option<T>` |
| `T[]` | `Vec<T>` (PostgreSQL only) |

### Output layout

```
src/rusma/
├── mod.rs        # Client, delegates, re-exports
├── models.rs     # User, Post, enums
├── inputs.rs     # UserWhereInput, UserCreateInput, ...
└── sql.rs        # table names, column names, SELECT lists as consts
```

- Every file starts with `// @generated by rusma. Do not edit.`
- Output is rustfmt-clean. Readable diffs matter.
- The user adds `mod rusma;` to `src/main.rs` or `src/lib.rs`. No macro injection.
- Generated files are committed so `cargo build` works without running the CLI first.

### Generated types

- Models and enums: `User`, `Post`, `Role`.
- Inputs: `UserWhereInput`, `UserWhereUniqueInput`, `UserOrderByInput`, `UserCreateInput`, `UserUpdateInput`, `UserInclude`.
- Shared filters: `StringFilter`, `IntFilter`, `DateTimeFilter`, and so on.
- Relation filters: `PostListRelationFilter` with `some`, `every`, and `none`.

## Query API

Keep Prisma's object-literal shape. No macro DSL.

```rust
use rusma::prelude::*;

let db = Client::new(&std::env::var("DATABASE_URL")?).await?;

// findMany
let users = db.user()
    .find_many()
    .where_(UserWhereInput {
        email: Some(StringFilter::contains("@example.com")),
        posts: Some(PostListRelationFilter {
            some: Some(Box::new(PostWhereInput {
                published: Some(true.into()),
                ..Default::default()
            })),
            ..Default::default()
        }),
        ..Default::default()
    })
    .order_by(UserOrderByInput::created_at(SortOrder::Desc))
    .take(20)
    .include(UserInclude::posts())
    .exec()
    .await?;

// findUnique
let user = db.user()
    .find_unique(UserWhereUniqueInput::id(1))
    .exec()
    .await?;                       // Option<User>

// create
let user = db.user()
    .create(UserCreateInput {
        email: "alice@example.com".into(),
        name: Some("Alice".into()),
        ..Default::default()
    })
    .exec()
    .await?;

// update
let user = db.user()
    .update(UserWhereUniqueInput::id(1))
    .data(UserUpdateInput { name: Some("Alice B.".into()), ..Default::default() })
    .exec()
    .await?;

// transaction
db.transaction(|tx| async move {
    let user = tx.user().create(/* ... */).exec().await?;
    tx.post().create(/* ... */).exec().await?;
    Ok::<_, rusma::Error>(user)
}).await?;

// raw
let rows: Vec<(i64, String)> = db
    .query_raw("SELECT id, email FROM users WHERE id = $1")
    .bind(1_i64)
    .fetch_all()
    .await?;
```

Method names follow Rust conventions. Prisma's `findMany` becomes `find_many`, `findUnique` becomes `find_unique`.

### Operations in v1

`find_many`, `find_first`, `find_unique`, `create`, `create_many`, `update`, `update_many`, `upsert`, `delete`, `delete_many`, `count`.

`include` supports one level of nesting. Relation fields are `Option<Vec<T>>` or `Option<Box<T>>`. A relation that was not included is `None`.

`select`, `aggregate`, `group_by`, `distinct`, and cursor pagination come after v1. `select` changes the result type, so it needs a type-level design before it ships.

### Errors

One `rusma::Error`:

- `NotFound`
- `UniqueConstraint { constraint: Option<String> }`
- `ForeignKeyConstraint { constraint: Option<String> }`
- `NotNullConstraint { column: Option<String> }`
- `Database(sqlx::Error)`
- `Config(String)`
- `Migration(String)`

Map sqlx errors instead of discarding them. Keep `source()` intact.

## CLI

```
rusma init [--provider postgresql|sqlite]
rusma generate [--schema PATH] [--out DIR]
rusma fmt [--check] [--schema PATH]
rusma check [--schema PATH]
rusma migrate dev --name NAME
rusma migrate deploy
rusma migrate status
rusma migrate reset
rusma db push
rusma db pull
rusma import sql PATH
rusma import drizzle PATH
```

- `generate` validates the schema before writing. Write to a temporary directory and replace only on success.
- `fmt` accepts a file or a directory.
- `check` runs syntax, semantics, and formatting. CI calls only `rusma check`.
- Exit codes: 0 success, 1 general error, 2 config error, 3 schema error, 4 connection error, 5 migration error.
- Commands that touch the database must not perform destructive work without `--yes`.

## Formatter

- Target the same output as `prisma format` for the supported grammar.
- Align field names, types, and attributes the way Prisma does.
- Keep `//` comments. Store trivia in the AST.
- Be idempotent. Running `fmt` twice produces no diff.
- Golden tests use input/output pairs produced by `prisma format` 7.10.1 and checked into the repo. Node is not a required CI dependency.
- Invalid input is not formatted. Emit diagnostics and exit.

## Validation

- Rusma's validator is authoritative. Reading the same file as the Prisma LSP is the hard requirement; diagnostic codes are Rusma's own.
- `rusma check --prisma` may shell out to `prisma validate` when a local Prisma install exists. Never make it required.
- Relation validation is the most delicate part of v1: self relations, one-to-one, one-to-many, and implicit many-to-many must follow Prisma's rules.

## Migrations

- Write SQL to `prisma/migrations/<UTC timestamp>_<name>/migration.sql`. Keep Prisma's directory layout so projects can move between tools.
- History lives in `_rusma_migrations`. Do not reuse `_prisma_migrations`; the checksum semantics differ and a partial mix will corrupt state.
- `migrate dev` diffs the schema against the database, generates SQL, and applies it. PostgreSQL uses a shadow database; SQLite uses a temporary file.
- Destructive changes (dropping a column, changing a type) stop unless `--accept-data-loss` is passed.
- `db push` applies the schema without writing history. Prototyping only.
- `db pull` reads `information_schema` or `sqlite_master` and writes `schema.prisma`. Back up an existing file before overwriting.

## Import from Drizzle and raw SQL

- v1 enters through SQL. `rusma import sql schema.sql` parses `CREATE TABLE` and emits `schema.prisma`.
- For Drizzle, the documented path is `drizzle-kit generate` or `drizzle-kit export`, then `rusma import sql`.
- Do not parse TypeScript `pgTable` / `sqliteTable` directly in v1. Adding SWC or tree-sitter conflicts with the small-toolchain goal.
- If direct TypeScript parsing becomes necessary, make it `rusma import drizzle --from-ts` and keep the dependency out of the core crates.

## Performance

### Targets

- Higher throughput than SeaORM 2.x on the same schema and query.
- Idle RSS at or below SeaORM. Fewer heap allocations per query.
- Binary size no larger than the equivalent SeaORM build.
- No schema parsing at cold start.

### Measurement

- `benches/` covers CRUD, relation include, bulk insert, and transactions.
- Compare against raw sqlx, SeaORM 2.x, and Rusma. Prax numbers are reference only because the requirements differ.
- Run on PostgreSQL 16 and a file-backed SQLite database. Report p50, p99, and QPS after warmup.
- Use `dhat` or `heaptrack` to count allocations over 10,000 queries.
- Store results under `docs/benchmarks/`. Any number quoted in the README must include the date and commit hash.

## Testing

- Parser: syntax, attributes, relations, comment preservation, error positions.
- Formatter: idempotence, parity with Prisma output, comment preservation.
- Codegen: generated code compiles. Use `trybuild` or a fixture crate.
- Runtime: in-memory SQLite for CRUD, include, transactions, and error mapping.
- PostgreSQL: GitHub Actions service container. Locally, run only when `DATABASE_URL` is set.
- SQL generation: snapshot the generated SQL. Do not compare `EXPLAIN` plans yet.
- Fuzzing the parser is post-v1.

## Git

- Rusma is its own repository. Do not keep it inside the home-directory repo that currently contains it.
- `main` is the trunk. Work on short-lived `feat/<scope>` or `fix/<scope>` branches and merge back.
- Conventional Commits, scope required: `feat(schema): parse composite types`, `fix(codegen): keep comments in generated docs`.
- Run `cargo fmt --check` and `cargo clippy -- -D warnings` before committing.
- Push, history rewrites, and tag operations need explicit approval each time.
- Publish to GitHub when the project is usable. Repository name and visibility are decided at that point.

## Open questions

Decide these when setting the goal. The recommendation is in parentheses.

1. Query API shape: typed input structs only, or also a macro DSL like `user::email::contains()`. (Structs only. Closer to Prisma and easier to read.)
2. Is `select` in v1, and if so, what happens to the result type. (Include only in v1. Redesign `select` later.)
3. Migration history: `_rusma_migrations` or Prisma-compatible `_prisma_migrations`. (Own table. Align with Prisma only if round-tripping is a requirement.)
4. Drizzle: parse TypeScript directly or require SQL. (SQL in v1.)
5. Where generator settings live: `rusma.toml` or a `generator rusma {}` block in the schema. (`rusma.toml`, so the Prisma LSP never sees an unknown generator.)
6. MSRV. Decide when dependencies are pinned. Provisional: 1.85, edition 2024.

## References

- Prisma Schema API (v7): https://www.prisma.io/docs/orm/reference/prisma-schema-reference
- Prisma 7 upgrade guide: https://www.prisma.io/docs/orm/more/upgrade-guides/upgrading-versions/upgrading-to-prisma-7
- sqlx: https://docs.rs/sqlx
- Prax ORM (reference): https://github.com/quinnjr/prax
