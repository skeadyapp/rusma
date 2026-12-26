# Rusma

A Prisma-like ORM for Rust.

`schema.prisma` stays the source of truth. `rusma generate` writes readable Rust types and a typed client. The runtime is a thin layer over sqlx, so there is no schema parsing at startup and no sidecar engine.

```prisma
model User {
  id        Int      @id @default(autoincrement())
  email     String   @unique
  name      String?
  createdAt DateTime @default(now())
  posts     Post[]
}

model Post {
  id       Int    @id @default(autoincrement())
  title    String
  author   User   @relation(fields: [authorId], references: [id], onDelete: Cascade)
  authorId Int
}
```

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

// select returns only the requested fields
let emails = rusma::query!(db.user.find_many {
    select: { id: true, email: true },
    orderBy: { id: asc },
})
.await?;
```

The macro reads `prisma/schema.prisma` at compile time and expands to the generated typed builders.

## Drizzle-shaped Rust API

The lower-level API is closer to Drizzle than to a struct literal DSL. Generated column modules remove `Some`, `..Default::default()`, and most of the ceremony.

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

let count = db.user()
    .count()
    .filter(and([
        user::email().ends_with("@example.com"),
        or([user::name().eq("Alice"), user::name().eq("Bob")]),
    ]))
    .exec()
    .await?;
```

Column handles support `eq`, `ne`, `gt`, `gte`, `lt`, `lte`, `in_`, `not_in`, `is_null`, `is_not_null`, `contains`, `starts_with`, `ends_with`, `contains_insensitive`, and `asc`/`desc`.

The generated typed builders are still available underneath:

```rust
let users = db.user()
    .find_many()
    .where_(UserWhereInput {
        email: Some(StringFilter::contains("@example.com")),
        ..Default::default()
    })
    .order_by(UserOrderByInput::created_at(SortOrder::Desc))
    .take(20)
    .include(UserInclude::posts())
    .exec()
    .await?;
```

## Status

Pre-release. The public API is being stabilized for 1.0.0.

Supported:

- Prisma 7 schema syntax for models, relations, indexes, native types, and defaults.
- Enums. PostgreSQL creates a native enum type; SQLite stores the labels as `TEXT`. Generated code exposes a `Copy` enum with `as_str()` and `FromStr`, and filters, ordering, and `query!` literals work the same on both providers.
- `DateTime @db.Date` and `DateTime @db.Time` on PostgreSQL, mapped to `rusma::Date` and `rusma::Time`.
- Named relations, including multiple relations between the same two models and named self-relations; ambiguous unnamed relations are rejected.
- Single-field and composite unique criteria (`@unique`, `@@unique`, `@@id`) in `WhereUniqueInput`.
- `rusma::query!` with Prisma-shaped `where`, `orderBy`, `include`, `select`, `omit`, `create`, `update`, `upsert`, and `createMany`.
- Drizzle-shaped `user::email().contains(...)`, `user::posts().some(...)`, `and`, `or`, `not`, and `include(user::posts())`.
- `AND`, `OR`, and `NOT` filters.
- `select`/`omit` return a generated local struct with only the requested fields.
- `rusma fmt`, `rusma check`, and byte-for-byte formatter parity fixtures against `prisma format` 7.10.1.
- Generated models, filter inputs, unique inputs, order inputs, create/update inputs, and include inputs.
- `find_many`, `find_first`, `find_unique`, `create`, `create_many`, `update`, `update_many`, `upsert`, `delete`, `delete_many`, `count`.
- One level of `include` for list and to-one relations.
- Interactive transactions with commit and rollback.
- Raw queries with bound parameters.
- SQLite and PostgreSQL runtime tests, including SQL injection and LIKE-pattern tests.
- PostgreSQL scalar arrays (`String[]`, `Int[]`, `Boolean[]`, and friends).
- `cuid()`, `cuid(2)`, `nanoid()`, `nanoid(n)`, and `uuid()` defaults without extra dependencies.
- `rusma migrate dev/deploy/status/reset`, `db push`, `db pull`, and `import sql`.

Not supported yet:

- Enum lists (`Role[]`) and `@db.Timetz`; validation rejects them (`RUS0112`, `RUS0143`).
- Implicit many-to-many relations (`Post[]` on both sides with no `@relation` fields). Validation rejects them as unsupported (`RUS0157`); add an explicit join model with `@relation(fields: ..., references: ...)`.
- Emulated relations (`relationMode = "prisma"`; `RUS0155`) and datasource `extensions` declarations (`RUS0156`). `relationMode = "foreignKeys"` is accepted because it matches Rusma's default. Create PostgreSQL extensions outside Rusma migrations.
- `aggregate`, `group_by`, `distinct`, and cursor pagination.
- Nested writes (`create` with nested `posts`).
- Multi-file schemas, views, and composite types.
- MySQL and other databases.
- Destructive schema changes in migrations (drops, type changes).
- `prisma.config.ts` parsing. Connection URLs come from `DATABASE_URL`, `rusma.toml`, or `RUSMA_SCHEMA` for the schema path.

## API stability

- Runtime enums (`Error`, `Param`, `NullType`, `SortOrder`, `QueryMode`, `PgSslMode`, `SqliteSynchronous`, `RelationKind`, `Dialect`, `Row`) are `#[non_exhaustive]`. Match them with a wildcard arm.
- `Error::Database` wraps `sqlx::Error`; unique, foreign-key, and not-null variants keep the original sqlx error as `source()`. This pins sqlx 0.9 for the 1.x line; a sqlx major upgrade is a breaking change.
- `ClientOptions` is `#[non_exhaustive]`. Build it from `ClientOptions::default()` or `new()` with `with_*` methods. `rusma_codegen::Options` follows the same pattern.
- `ScalarFilter`, `StringFilter`, and `ListRelationFilter` keep their public fields fixed for 1.x; generated code constructs them with struct literals and `..Default::default()`.
- Generated `*CreateInput` structs keep their `Default` implementation for 1.x struct-update syntax. Fields that Prisma marks as required without a default are filled with documented placeholders by `Default`: empty strings or byte vectors, zero numbers, `false`, `Utc::now()`, `Json::Null`, and `Uuid::nil()`. `query!` rejects omitted required fields at compile time; direct callers must set required fields explicitly.
- Public traits implemented by generated code (`WhereInput`, `WhereUnique`, `OrderBy`, `CreateInput`, `UpdateInput`, `Include`, `Model`, `IntoParam`, `FromColumn`, `FromRusmaRow`) only gain new methods with default implementations during 1.x. Required methods, associated types, and associated consts are not added in a minor release.
- Generated files contain `RUSMA_GENERATED_VERSION`; the runtime exports `RUSMA_VERSION`. Generated code and the runtime are compatible across patch releases within the same `major.minor` line. A runtime minor upgrade may change generated-code details, so regenerate `src/rusma/` with the matching `rusma` version and compare `RUSMA_GENERATED_VERSION` with `RUSMA_VERSION`.
- `Row` wraps sqlx row types. Rusma re-exports `chrono` 0.4, `uuid` 1, `serde_json` 1, `rust_decimal` 1, and `sqlx` 0.9 types; upgrading any of those majors is treated as a breaking change.
- Per-crate policy: `rusma` is the only crate with a 1.x Rust API compatibility guarantee. `rusma-macros` is versioned in lockstep with `rusma` and is used through `rusma::query!`. `rusma-schema`, `rusma-codegen`, `rusma-cli`, and `rusma-sql` (except items re-exported from `rusma`) are build-time or binary-facing crates; their Rust APIs may change in minor releases. The stable contracts are the schema grammar, generated-code surface, CLI commands and exit codes, `rusma.toml` keys, and migration format. `rusma-e2e` is test-only and unpublished. All published crates share one version and are released together.
- Model fields named `and`, `or`, or `not` are rejected by code generation because generated `WhereInput` structs reserve those names for boolean filter groups. Rename the field or map it to a different Prisma field name.

## CLI contract

Exit codes: `0` success, `1` formatting check failure or unknown command, `2` usage/config/I/O error, `3` schema or code generation error, `4` database connection error, `5` migration or introspection failure.

Diagnostics use `RUSxxxx` codes: `RUS0001`-`RUS0004` and `RUS0010` cover lexer/parser errors; `RUS0100`-`RUS0157` cover datasource, type, relation, default, attribute, key, and mapping validation. New checks add new codes rather than reusing an old one for a different meaning.

`check` runs every check `generate` performs without writing files, so a schema that fails `generate` also fails `check` with exit code 3. Validation rejects multiple primary-key declarations, keys on relation or list fields, optional fields in `@@id`, empty or duplicate key blocks, duplicate unique criteria or constraint names, unknown datasource keys, `@@schema`/`@@fulltext`, and unsupported attribute arguments (`RUS0144`-`RUS0154`). `relationMode = "prisma"` (`RUS0155`), datasource `extensions` (`RUS0156`), and implicit many-to-many relations (`RUS0157`) are rejected as unsupported; `relationMode = "foreignKeys"` is accepted.

Value flags (`--schema`, `--out`, `--name`, `--provider`, `--database-url`) require a value and exit 2 when the value is missing, empty, or replaced by another flag. Paths in `rusma.toml` must stay inside the project (`..` and absolute paths are rejected). `--schema` and `--out` cannot point at the project root; `--out .` and `--out ""` exit 2.

For SQLite, `migrate deploy`, `migrate reset`, and `db pull` exit 4 when the database file is missing instead of creating an empty one. `migrate status` is read-only. `migrate reset --yes` on PostgreSQL drops only base tables in `public` (including `_rusma_migrations`) inside a transaction instead of running `DROP SCHEMA public CASCADE`; unrelated views, functions, extensions, ownership, and grants survive, while dependent objects follow PostgreSQL `CASCADE` rules. On SQLite it drops all user tables and views.

`db pull` and `import sql` validate and run code generation checks on the generated schema before touching files, copy an existing schema to a new backup (`schema.prisma.bak`, then `.bak.1`, and so on; existing backups are never overwritten), and replace the schema through a temporary file and rename. A failed validation, codegen check, or backup aborts with exit code 3 or 2 without touching the schema. `fmt` also writes through a temporary file and rename. `generate` removes staged `.rs.tmp` files and reports files already replaced when a rename fails.

`import sql` accepts an optional `public.` qualifier on table, index, and `REFERENCES` names; other schemas are rejected. An unclosed `CREATE TABLE` is an error. The lexer and parser borrow tokens from the input where possible. `CREATE TYPE ... AS ENUM`, `DATE`, and `TIME` columns are imported back as `enum` blocks and `@db.Date`/`@db.Time` fields.

`migrate dev` writes `CREATE TYPE` before the tables that use the enum type, and `migrate reset --yes` drops the schema's enum types so the migrations can run again. A change to the labels of an existing enum only warns, because PostgreSQL cannot remove or reorder labels without rewriting the type.

`check --prisma` exits 2 when `prisma` cannot be launched and 3 when `prisma validate` fails. On Windows, `prisma.cmd` and `prisma.bat` on `PATH` (respecting `PATHEXT`) are run through `cmd.exe`.

`rusma.toml` keys are frozen for 1.x:

- Root: `schema` (relative path).
- `[generate]`: `out` (relative path).
- `[database]`: `url`, `max_connections`, `acquire_timeout_secs`, `test_before_acquire`, `sqlite_synchronous` (`full`, `normal`, `off`), `sslmode` (`disable`, `allow`, `prefer`, `require`, `verify-ca`, `verify-full`), `ssl_root_cert`. Unknown sections and keys are errors.
- `RUSMA_SCHEMA` overrides the schema path for both the CLI and `query!`; `--schema` overrides it per command.

Migration format is frozen for 1.x: SQL lives in `prisma/migrations/<YYYYMMDDHHMMSS>_<name>/migration.sql`, and history lives in `_rusma_migrations(id, checksum, applied_at)`. Checksums are lowercase SHA-256 hex of the file with trailing whitespace trimmed. A stored 16-character lowercase FNV-1a checksum from an earlier build is accepted when it matches and rewritten as SHA-256 by `migrate deploy`.

## Build and test

```bash
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

PostgreSQL tests are skipped unless `RUSMA_TEST_PG_URL` is set:

```bash
docker run -d --name rusma-pg \
  -e POSTGRES_PASSWORD=postgres \
  -e POSTGRES_DB=rusma \
  -p 5433:5432 postgres:16

RUSMA_TEST_PG_URL=postgresql://postgres:postgres@localhost:5433/rusma \
  cargo test -p rusma-e2e --test postgres
```

## Benchmarks

Results and methodology are in [`docs/benchmarks/README.md`](docs/benchmarks/README.md).

- SQLite in-memory: about 155k point selects/s (raw rusma 168k, sqlx `query_as` 168k) and 699k inserted rows/s, with cold start at about 200us for connect plus the first query.
- PostgreSQL, same machine and dataset: Rusma reads reached about 2.8k q/s through the pool against sqlx's 2.7k, and 4.0k q/s with a held connection. Bun.sql measured 3.3k-3.7k on an earlier run, so the held-connection result is in the same band or above it; read runs move 10-15% between sessions. SeaORM with the same pool settings lands within a few percent of Rusma.
- PostgreSQL `create_many` uses `UNNEST`. Timing input construction plus the insert, it reached 18k rows/s at 1,000 rows and 38k rows/s at 100 rows against SeaORM's 12k and 39k and raw sqlx's 18k and 44k in the same run. The client-side cost is about 0.05us per row; fsync dominates the rest.
- The remaining gap to Bun.sql is pool checkout, which a held connection removes, and the driver itself. The client-side insert cost is level with raw sqlx.

For latency-sensitive sequential loops, hold one connection:

```rust
let conn = db.connection().await?;
for id in ids {
    let user = conn.user().find_unique(UserWhereUniqueInput::id(id)).exec().await?;
}
```

Published numbers from other projects differ by 5-10x because of hardware, network, and query shape. Only same-machine results are directly comparable.

```bash
# SQLite microbenchmark
cargo run --release -p rusma-e2e --example bench

# Rusma vs SeaORM vs raw sqlx on PostgreSQL
cargo run --release --bin rusma-bench --manifest-path benchmarks/compare/Cargo.toml

# Protocol and pool latency isolation
cargo run --release --bin pg_latency --manifest-path benchmarks/compare/Cargo.toml
cargo run --release --bin pg_latency --manifest-path benchmarks/compare/Cargo.toml -- --current-thread

# Prisma, Drizzle, Knex, TypeORM, pg
cd benchmarks/js && npm install && npx prisma generate && npx tsx bench.ts

# Bun.sql
cd benchmarks/js && bun run bun-bench.ts
```

## CLI

```bash
rusma init --provider sqlite
rusma check
rusma generate
rusma migrate dev --name init
rusma db push
rusma db pull
rusma import sql schema.sql --provider postgresql
```

`rusma init` creates `prisma/schema.prisma`, `rusma.toml`, and `.env`.

`rusma.toml`:

```toml
[generate]
out = "src/rusma"

[database]
url = "${DATABASE_URL}"
# Optional pool tuning:
# max_connections = 10
# acquire_timeout_secs = 30
# test_before_acquire = false
# SQLite only: full (default), normal, or off. `off` can corrupt the
# database on power loss; `normal` is the usual WAL pairing.
# sqlite_synchronous = "normal"
# PostgreSQL TLS. Without these, the URL's sslmode applies (sqlx defaults to
# prefer, which falls back to plaintext). Use verify-full for remote servers.
# sslmode = "verify-full"
# ssl_root_cert = "certs/ca.pem"
```

`sslmode` follows libpq: `disable`, `allow`, `prefer`, `require`, `verify-ca`,
or `verify-full`. Only `verify-ca` and `verify-full` check the server
certificate; `require` encrypts without verifying the certificate or host name.
For any database reached over a network, set `sslmode = "verify-full"` (or pass
`?sslmode=verify-full` in the URL) and point `ssl_root_cert` at the CA that
issued the server certificate.

`rusma` enables PostgreSQL TLS by default (rustls with bundled Mozilla roots), so `sslmode=require` works against hosted databases. `default-features = false` turns off both the `macros` and `tls` features; use `features = ["macros"]` or `features = ["tls"]` to pick one.

Generated code lives in `src/rusma/` and is meant to be committed, so `cargo build` works without running the CLI first.

`query!` lives behind the default `macros` feature. If a project only uses the generated builders, `rusma = { version = "...", default-features = false }` avoids compiling the proc macro and its parser. The macro parses the schema once per compiler process and caches it by file timestamp.

## Security

- Every user value is sent as a bound parameter. No string interpolation.
- Identifiers come from the schema, are quoted with double quotes, and embedded quotes are doubled.
- `LIKE` patterns escape `%`, `_`, and `\`.
- Raw SQL goes through `sqlx::AssertSqlSafe`, marking the SQL string as trusted while keeping values bound. Do not put user input into the SQL string.
- The test suite includes payloads such as `' OR '1'='1`, `'; DROP TABLE "User"; --`, `%`, `_`, and a malicious mapped table name.

## Architecture

```
crates/
├── rusma          runtime: client, model traits, query builders, filters, IDs
├── rusma-schema   lexer, parser, AST, formatter, validator, DDL import
├── rusma-sql      dialects, parameterized SQL builder
├── rusma-codegen  schema AST to Rust code
└── rusma-cli      the `rusma` binary
```

Dependencies are deliberately small. The parser, formatter, TOML reader, CLI argument parser, SHA-256 for CUID2, and benchmark harness are implemented in-tree instead of pulling in extra crates.

## License

MIT OR Apache-2.0.
