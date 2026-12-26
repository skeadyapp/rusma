# Rusma

A Rust ORM that keeps Prisma's developer experience. `schema.prisma` stays the single source of truth, a CLI generates the Rust types and client, and the runtime runs on sqlx.

This file is the design note and working agreement for anyone building Rusma, human or agent. It separates what is decided from what is still open.

## Decisions

| Area | Decision |
|---|---|
| Schema | Use `schema.prisma` as-is. Prisma 7 syntax only |
| Databases | SQLite and PostgreSQL |
| Code generation | `rusma generate` writes `.rs` files into `src/rusma/`. No proc macros |
| Runtime | sqlx 0.9 underneath, wrapped by Rusma's own traits |
| Toolchain | One `rusma` binary. No Node and no Prisma CLI |
| License | MIT OR Apache-2.0 |
| MSRV | Rust 1.94, required by sqlx 0.9 |
| Prior art | Do not adopt Prax ORM |

### Why not Prax ORM

Checked Prax 0.14.0 in December 2026.

- Its schema is a custom `prax/schema.prax` format. Prisma schemas go through a one-way `prax-import` conversion.
- Its query API is a macro DSL, not Prisma's object-literal shape.
- Code generation is proc-macro centered.
- `cargo build -p prax-orm-cli` fails at commit `e9fd7c9` with `E0599: no variant named Unix for tokio_postgres::config::Host`.

`prisma-client-rust` stopped at Prisma 4.8 and is unmaintained.

## Dependency policy

Do not add a crate when a small in-tree implementation is enough. Rusma currently avoids `clap`, `anyhow`, `thiserror`, `dotenvy`, `indexmap`, `syn`, `quote`, `prettyplease`, `tempfile`, `criterion`, and `rand`.

Already in-tree:

- Command line parsing.
- TOML and `.env` reading.
- Error types and `Display` implementations.
- Rust code emission with escaped string literals.
- SHA-256 for CUID2.
- Benchmark harness.

Keep dependencies that carry real value: `sqlx`, `chrono`, `uuid`, `serde_json`, `rust_decimal`, and `tokio` (async mutex and tests).

`rusma-macros` is the one exception: `syn`, `quote`, and `proc-macro2` are needed to parse Prisma-shaped syntax at compile time. The macro is behind the default `macros` feature, and PostgreSQL TLS is behind the default `tls` feature, so `rusma` with `default-features = false` compiles neither.

## Goals

- Drop an existing Prisma `schema.prisma` into a project and have it work with the Prisma LSP.
- A query API close to Prisma Client: typed per-model inputs and `include`.
- Comparable read overhead to SeaORM with matched pool settings; smaller memory use and binary size.
- No hand-written model definitions.
- One binary for init, generate, fmt, check, migrate, db pull, and import.

## Non-goals for v0.1

- MongoDB, MySQL, SQL Server, CockroachDB.
- Prisma's JS runtime and query engine.
- Prisma Accelerate.
- `select`, `aggregate`, `group_by`, `distinct`, cursor pagination.
- Nested writes.
- Multi-file schemas, views, composite types.
- Destructive migrations (column drops, type changes).
- A new LSP server.

## Architecture

```
crates/
├── rusma          runtime: Client, Model, query builders, filters, IDs, errors
├── rusma-schema   lexer, parser, AST, formatter, validator, DDL import, DDL render
├── rusma-sql      Dialect, Param, SqlBuilder, identifier quoting
├── rusma-codegen  schema AST to Rust source
├── rusma-cli      the `rusma` binary and migration engine
└── rusma-e2e      generated-code integration tests and benchmarks
```

Dependency direction: `rusma-cli → rusma-codegen → rusma-schema`, and `rusma-cli → rusma → rusma-sql`. Generated code depends only on `rusma`.

### Runtime

- `rusma` owns a `PgPool` or `SqlitePool` inside `Client`. sqlx types do not leak into generated code.
- Pools disable sqlx's per-acquire health check. A connection is pinged only after 60 seconds idle. This removes one round trip from every query.
- `Client::connection()` checks out one connection and pins it for sequential, latency-sensitive loops.
- `Dialect` handles placeholders (`$1` vs `?`).
- Generated code embeds table names, column names, and SELECT lists as `const` values.
- Every query is parameterized. Values are never interpolated.
- `sqlx::AssertSqlSafe` marks the generated SQL string as trusted. The SQL string is built only from schema identifiers and static fragments.
- Prepared statements use sqlx's cache.
- A query allocates one `String` and one `Vec<Param>` in the common path.

## Schema

### Location and configuration

- Default schema path: `prisma/schema.prisma`.
- Override with `--schema` or `RUSMA_SCHEMA`.
- Connection URL: `--database-url`, `DATABASE_URL`, or `rusma.toml`.
- `prisma.config.ts` is not read.
- Prisma `generator` blocks are parsed and ignored.
- Rusma settings live in `rusma.toml`.

```toml
[generate]
out = "src/rusma"

[database]
url = "${DATABASE_URL}"
```

### Accepted grammar

- `datasource`, `generator`, `model`, `enum`.
- `view` and `type` blocks parse, but code generation rejects them.
- `@id`, `@@id`, `@unique`, `@@unique`, `@default`, `@relation`, `@map`, `@@map`, `@@index`, `@@ignore`, `@updatedAt`.
- Referential actions: `Cascade`, `Restrict`, `NoAction`, `SetNull`, `SetDefault`.
- Native types such as `@db.VarChar(255)` and `@db.Uuid`.
- `///` doc comments and `//` line comments. Both survive formatting.
- Single-file schemas.

Prisma 7 deprecates `url`, `directUrl`, and `shadowDatabaseUrl` in `datasource`. Rusma works without them. If present, they are accepted but not used.

### Validation

- Syntax errors and semantic errors report `file:line:col` and a `RUSxxxx` code.
- Checks include unknown attributes, undefined types, missing unique criteria, relation column mismatches, duplicate model and field names, duplicate mapped names, ambiguous unnamed relations, SQLite scalar lists, invalid defaults, and unsupported native types. Enum fields are scalar on both providers (`RUS0112` rejects enum lists): PostgreSQL creates a native enum type, SQLite stores the labels as `TEXT`. `@db.Date` and `@db.Time` are supported for PostgreSQL on `DateTime` fields; `@db.Timetz` is rejected (`RUS0143`).
- Key and attribute validation adds `RUS0144`-`RUS0154`: multiple primary-key declarations, keys on non-scalar or list fields, optional fields in `@@id`, empty or duplicate key blocks, duplicate unique criteria or constraint names, unknown datasource keys, `@@schema`/`@@fulltext`, and unsupported attribute arguments. `relationMode = "foreignKeys"` is accepted as the default; `relationMode = "prisma"` (`RUS0155`), datasource `extensions` (`RUS0156`), and implicit many-to-many relations (`RUS0157`) are rejected as unsupported.
- `rusma_codegen::check(schema)` runs every codegen check without writing files; `rusma check` calls it so validation, codegen, and formatting stay in parity.
- Unsupported features fail loudly. Nothing is silently dropped.

### Formatter

- Targets `prisma format` output for the supported grammar.
- Aligns field names, types, and attribute columns.
- Preserves `//` comments.
- Idempotent.
- Rejects invalid syntax instead of guessing.

## Generated code

### Names

- Models stay PascalCase.
- Field names become snake_case (`createdAt` → `created_at`).
- Database names come from `@map` / `@@map`, otherwise the original names.
- Enum variants keep the Prisma value. Invalid Rust identifiers are sanitized; `as_str()` and `FromStr` keep the database value.

### Types

| Prisma | Rust |
|---|---|
| `String` | `String` |
| `String @db.Uuid` | `rusma::Uuid` |
| `Int` | `i32` |
| `BigInt` | `i64` |
| `Float` | `f64` |
| `Decimal` | `rusma::Decimal` |
| `Boolean` | `bool` |
| `DateTime` | `rusma::DateTime<rusma::Utc>` |
| `Json` | `rusma::Json` |
| `Bytes` | `Vec<u8>` |
| `Uuid` | `rusma::Uuid` |
| enum | generated enum |
| `DateTime @db.Date` | `rusma::Date` (PostgreSQL) |
| `DateTime @db.Time` | `rusma::Time` (PostgreSQL) |
| `T?` | `Option<T>` |
| `T[]` | `Vec<T>` (PostgreSQL) |

Enums resolve to one scalar kind. `String`, `Date`, `Time`, and `Enum` each drive the Rust type, filters, parameter binding, row getter, and DDL, so a new native type only has to be classified once. Enum values never use sqlx type derivation: they travel as strings. PostgreSQL reads cast the column to `text`, writes and comparisons cast the parameter to the enum type (with one cast per `IN`/`NOT IN` value, so lists stay a literal `IN (...)` rather than a single array parameter), and nullable updates cast `NULL` too. SQLite uses no casts.

### Output

```
src/rusma/
├── mod.rs        Client, delegates, re-exports
├── models.rs     structs, enums, Model impls, include loading
├── inputs.rs     where, unique, order, include, create, update inputs
└── sql.rs        table and column name constants
```

- Each file starts with `// @generated by rusma. Do not edit.`
- Generated files are committed so `cargo build` works without the CLI.
- The user adds `mod rusma;` to `src/main.rs` or `src/lib.rs`.

## Query API

`rusma::query!` is the public shape. It reads the schema at compile time and expands to the generated typed builders.

```rust
let users = rusma::query!(db.user.find_many {
    where: {
        email: { contains: "@example.com" },
        posts: { some: { published: true } },
    },
    orderBy: { createdAt: desc },
    take: 20,
    include: { posts: true },
})
.await?;
```

Supported operations: `find_many`/`findMany`, `find_first`/`findFirst`, `find_unique`/`findUnique`, `count`, `create`, `create_many`/`createMany`, `update`, `update_many`/`updateMany`, `upsert`, `delete`, `delete_many`/`deleteMany`.

Supported clauses: `where` (including `AND`, `OR`, `NOT`, `some`, `every`, `none`, string operators, comparison operators, `in`, `notIn`, `isNull`), `orderBy`, `take`, `skip`, `include` (one level), `select`, `omit`, `data`, `create`, `update`.

`count` also accepts `take` and `skip`; the result is the number of rows after slicing, not the whole table.

String filters escape `%`, `_`, and `\`, so `contains: "50%"` matches a literal percent sign. Prisma treats those characters as wildcards; this is an intentional difference that keeps user input from changing the pattern.

`select`/`omit` return a generated local struct with only the requested fields. They work on `find_many`, `find_first`, and `find_unique`, and cannot be combined with `include` yet.

Not supported by the macro yet: `distinct`, `cursor`, `groupBy`, `aggregate`, nested includes, nested writes, and to-one relation filters.

`@expression` escapes a value or filter into raw Rust:

```rust
where: { createdAt: { gte: @cutoff } }
```

### Drizzle-shaped lower layer

Generated column modules remove most of the struct-literal ceremony. `query!` expands to the same builders, so both layers share one execution path.

```rust
use rusma::{and, not, or};

let users = db.user()
    .find_many()
    .filter(user::email().contains("@example.com"))
    .filter(user::posts().some(post::published().eq(true)))
    .filter(not(user::name().eq("Banned")))
    .order_by(user::created_at().desc())
    .take(20)
    .include(user::posts())
    .exec()
    .await?;
```

`filter` accepts `rusma::Condition`. `and`, `or`, and `not` compose conditions. `include` accepts either the generated `UserInclude` or a relation handle such as `user::posts()`.

The generated typed builders remain available:

```rust
let users = db.user()
    .find_many()
    .where_(UserWhereInput {
        email: Some(StringFilter::contains("@example.com")),
        ..Default::default()
    })
    .include(UserInclude::posts())
    .exec()
    .await?;
```

Method names are snake_case. Prisma's camelCase names are accepted by the macro.

### Operations

`find_many`, `find_first`, `find_unique`, `create`, `create_many`, `update`, `update_many`, `upsert`, `delete`, `delete_many`, `count`.

Relations use `Option<Vec<T>>` or `Option<Box<T>>`. `include` supports one level. A relation that was not included is `None`. Included children come back in database order and `include` cannot limit them yet.

### Errors

`rusma::Error` covers `Database`, `NotFound`, `UniqueConstraint`, `ForeignKeyConstraint`, `NotNullConstraint`, `Config`, `Migration`, and `InvalidQuery`. sqlx errors stay reachable through `source()`.

### Client-side defaults

`@default(uuid())`, `@default(uuid(7))`, `@default(cuid())`, `@default(cuid(2))`, `@default(nanoid())`, and `@default(nanoid(n))` are generated in Rust. No database default is required. `autoincrement()`, `now()`, literals, and `dbgenerated()` use database defaults. JSON values are stored and bound as JSONB; `@db.Json` is created as JSONB so reads and writes stay consistent.

## CLI

```
rusma init [--provider postgresql|sqlite]
rusma generate [--schema PATH] [--out DIR]
rusma fmt [--check] [--schema PATH]
rusma check [--prisma] [--schema PATH]
rusma migrate dev --name NAME
rusma migrate deploy
rusma migrate status
rusma migrate reset --yes
rusma db push
rusma db pull
rusma import sql PATH [--provider postgresql|sqlite] [--out PATH]
```

- `generate` validates first and writes all files only after code generation succeeds. Files are staged as `.rs.tmp` and renamed into place; on a rename failure, remaining temp files are removed and already-replaced files are reported.
- `check` runs syntax, semantics, codegen checks, and formatting. Exit code 3 for schema/codegen errors, 1 for formatting. `check --prisma` exits 2 when prisma cannot launch and 3 when `prisma validate` fails.
- `rusma.toml` paths must stay inside the project; `--schema`/`--out` reject empty values and paths resolving to the project root. Value flags reject a missing value or a following flag with exit 2.
- `db pull` and `import sql` validate and run `rusma_codegen::check` on the generated schema before formatting or writing; codegen failures exit 3 without a backup or write. They then atomically replace the schema, backing up an existing file to the first free `.bak`, `.bak.1`, ... name; backup failure aborts.
- Database commands take `--database-url` or use `DATABASE_URL`. SQLite `migrate deploy`, `migrate reset`, and `db pull` require an existing file (exit 4); `migrate status` is read-only.
- Pool settings come from `[database]` in `rusma.toml`: `max_connections`, `acquire_timeout_secs`, `test_before_acquire`, and for SQLite `sqlite_synchronous` (`full`, `normal`, `off`; `off` can corrupt the database on power loss).
- PostgreSQL connections use TLS when the server asks for it (default `tls` feature, rustls with bundled roots). `[database] sslmode` and `ssl_root_cert` override the URL; use `verify-full` for remote servers because `require` does not verify the certificate or host name.
- Destructive commands require `--yes`.

## Migrations

- SQL lives in `prisma/migrations/<UTC timestamp>_<name>/migration.sql`.
- History lives in `_rusma_migrations`.
- `migrate dev` introspects the live database, diffs the schema, writes SQL, and applies it in a transaction.
- `migrate deploy` checks the stored checksum of applied migrations and refuses to run when a file changed. Checksums are SHA-256 of the file with trailing whitespace trimmed. A stored 16-character FNV-1a checksum from an earlier build is accepted when it matches and rewritten as SHA-256.
- A failed `migrate dev` removes the migration directory it wrote, so a later deploy never picks up an unapplied file.
- `db push` applies the diff in one transaction without history.
- The diff creates missing tables, columns, and indexes. It never drops objects, and it prints a warning for changes it cannot apply yet: unique constraints on existing tables, new foreign keys, foreign-key referential-action changes, index definition changes, primary key, type, nullability, and default changes, plus columns, tables, indexes, unique constraints, and foreign keys that are no longer in the schema.
- Relation sides are paired by `@relation("Name")`; multiple relations between the same two models must be named, and unnamed ambiguous relations are rejected during validation.
- Enum columns are created as a PostgreSQL enum type; `migrate dev` emits `CREATE TYPE` before the tables that use it, and `migrate reset` drops the schema's enum types so re-applying works. Enum label changes (adding, renaming, or reordering existing labels) only warn.
- PostgreSQL `@db.Date` and `@db.Time` columns are created as `DATE` and `TIME`.
- PostgreSQL and SQLite both apply migrations transactionally.
- `migrate reset --yes` on PostgreSQL drops only base tables in `public` (excluding `spatial_ref_sys`) inside a transaction, not the schema; unrelated views and functions survive. On SQLite it drops user views first and then tables with deferred foreign keys.
- `split_sql` scans bytes and tracks trigger block depth incrementally, keeping large `CREATE TRIGGER` bodies linear.
- There is no shadow database in v0.1.

## Import and introspection

- `rusma import sql` parses `CREATE TABLE` and `CREATE INDEX` statements for the PostgreSQL and SQLite subsets, including `::` casts, single-quoted defaults, and index `DESC`/operator-class clauses. Tokens borrow slices from the SQL where possible. An optional `public.` qualifier is accepted on tables, index targets, and `REFERENCES`; other schemas are rejected. Unclosed `CREATE TABLE` statements are errors.
- `rusma db pull` introspects `sqlite_master` or `information_schema` read-only and writes `schema.prisma`; a missing SQLite file is an error, not an empty database.
- Foreign keys become relation fields, including back-relations; nullable foreign keys produce optional relation fields.
- Tables without a primary or unique key get `@@unique` over all columns so the schema validates.
- PostgreSQL enum columns become enum blocks with `@map` labels, and `DATE`/`TIME` columns become `DateTime @db.Date` / `DateTime @db.Time`; both round-trip through validation and `rusma_codegen::check`.
- PostgreSQL `_rusma_migrations` and `_prisma_migrations` tables are excluded from introspection.
- Indexes are imported: a non-unique index becomes `@@index`, a standalone unique index becomes `@@unique`, and a non-default name is kept with `map:`. Indexes that only back a primary key or unique constraint are not duplicated. For a unique index, `map:` is the constraint/index name rather than a separate index name. Single-field `@@unique` and `@@id` become single-field `WhereUniqueInput` criteria.
- PostgreSQL array columns keep their element type (`String[]`, `Int[]`, and `String[] @db.Uuid` for UUID arrays).
- Partial and expression indexes cannot be expressed in a Prisma schema; `import sql` and `db pull` skip them (SQLite predicates and expressions, PostgreSQL `indpred`, `indexprs`, `INCLUDE` columns, invalid and exclusion indexes).
- `@ignore` and `@@ignore` are rejected with a diagnostic instead of silently generating or migrating ignored fields.

## Security

- Values always travel as bound parameters.
- Identifiers are quoted, and embedded quotes are doubled. Tests include a table and column name containing `"; DROP TABLE "User"; --`.
- LIKE patterns escape `%`, `_`, and `\`.
- Raw SQL is explicitly marked with `sqlx::AssertSqlSafe`. Users must not interpolate values into the SQL string.
- Unsupported URL errors report only the scheme, never user info or passwords.
- `query!` validates enum, DateTime and UUID literals at expansion time instead of panicking at run time.
- `dbgenerated("...")` content is emitted into the DDL as-is and executed by migrations. Treat imported SQL defaults as code.
- `rusma import sql` never executes imported SQL.
- Migration statements are built from schema identifiers and quoted before execution.

## Testing

- `cargo test --workspace`.
- SQLite integration: CRUD, filters, sorting, pagination, include, relation filters, `AND`/`OR`/`NOT`, composite unique, mapped columns, cascade delete, transactions, upsert, identifier quoting, held connections.
- Relations: composite foreign keys, self-references, and include matching on every key column.
- `rusma::query!`: Prisma-shaped reads, writes, and `select`/`omit` through the macro. The expansion includes the schema via `include_str!` so edits re-expand, and validates literals at compile time.
- Security: injection payloads through filters, writes, unique inputs, raw binds and identifiers; `import sql` never executes SQL; DDL quoting.
- Compatibility: a realistic Prisma 7 schema parses, validates and formats idempotently; invalid schemas report `RUSxxxx` codes.
- Drizzle-shaped column filters, logical conditions, ordering, relation filters, and includes.
- Behavior: missing rows, invalid inputs, empty batches, zero limits, pagination, nullable update semantics, defaults, typed FK/unique errors, raw queries, transaction read-your-writes, concurrent pool queries.
- Unique constraints: single, composite, nullable, upsert conflict targets, atomic create_many, rollback, injection, delete by composite key.
- Formatter: golden fixture produced by `prisma format` 7.10.1.
- SQL injection: classic payloads, LIKE wildcards, update/delete scoping, unique inputs, raw query binding.
- PostgreSQL: the same flows plus scalar arrays and UUID columns, native enums, `@db.Date`/`@db.Time`, named multi-relations, and large `IN`/`NOT IN` lists, gated by `RUSMA_TEST_PG_URL`.
- Enums: SQLite and PostgreSQL round trips, `@map`/`@@map` labels, filters, ordering, `in`/`notIn`, nullable updates, counts, column filters, `query!` literals and projections, and invalid labels read from SQLite returning an error instead of panicking.
- CLI: init, check, generate, migrate, status, db pull, fmt, import, invalid schema exit codes, missing flag values, root path rejection, non-overwriting backups, atomic writes, partial generate cleanup, SQLite view reset, `public.` import qualifiers, and a Windows `prisma.cmd` shim test.
- Config: shared `rusma-schema::config` parsing for CLI and macro, including `.env`, `${VAR}`, and safe relative paths.
- Performance: `split_sql` large-trigger linear scan regression.
- Schema: parser, formatter idempotence, validation, DDL parsing, DDL rendering and quoting.

Benchmarks live outside the workspace so the core dependency graph stays small:

- `cargo run --release -p rusma-e2e --example bench` for SQLite.
- `cargo run --release --bin rusma-bench --manifest-path benchmarks/compare/Cargo.toml` for Rusma vs SeaORM vs raw sqlx.
- `benchmarks/js` for Prisma, Drizzle, Knex, TypeORM, pg, and Bun.sql.
- Results and caveats live in `docs/benchmarks/README.md`.

## Git

- `main` is the trunk. Work on short-lived `feat/<scope>` or `fix/<scope>` branches.
- Conventional Commits with a required scope.
- Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` before committing.
- Push, history rewrites, and tag operations need explicit approval.
- Publish to GitHub when the project is usable. Repository name and visibility are decided at that point.

## Open questions

1. `select` and projection result types. Deferred.
2. Nested writes. Deferred.
3. Prisma-compatible `_prisma_migrations`. Not planned; use `_rusma_migrations`.
4. Direct TypeScript Drizzle parsing. v0.1 uses SQL from `drizzle-kit`.
5. Multi-file schemas. Deferred.

## References

- Prisma Schema API (v7): https://www.prisma.io/docs/orm/reference/prisma-schema-reference
- Prisma 7 upgrade guide: https://www.prisma.io/docs/orm/more/upgrade-guides/upgrading-versions/upgrading-to-prisma-7
- sqlx: https://docs.rs/sqlx
- Prax ORM (reference): https://github.com/quinnjr/prax
