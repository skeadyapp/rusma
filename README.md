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

v0.1.0. Usable for SQLite and PostgreSQL projects that fit the supported subset.

Supported:

- Prisma 7 schema syntax for models, enums, relations, indexes, native types, and defaults.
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

- `aggregate`, `group_by`, `distinct`, and cursor pagination.
- Nested writes (`create` with nested `posts`).
- Multi-file schemas, views, and composite types.
- MySQL and other databases.
- Destructive schema changes in migrations (drops, type changes).
- PostgreSQL enum introspection (enums are imported as `String`).
- `prisma.config.ts` parsing. Connection URLs come from `DATABASE_URL` or `rusma.toml`.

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

#[database]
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
