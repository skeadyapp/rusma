# Rusma

[![crates.io](https://img.shields.io/crates/v/rusma.svg)](https://crates.io/crates/rusma)
[![docs.rs](https://img.shields.io/docsrs/rusma)](https://docs.rs/rusma)
[![CI](https://github.com/skeadyapp/rusma/actions/workflows/ci.yml/badge.svg)](https://github.com/skeadyapp/rusma/actions/workflows/ci.yml)
[![license](https://img.shields.io/crates/l/rusma.svg)](https://github.com/skeadyapp/rusma#license)

A schema-driven ORM for Rust. Keep `schema.prisma` as the source of truth, run `rusma generate`, and use typed Rust queries that run on sqlx.

Rusma currently supports SQLite and PostgreSQL, with a Prisma-shaped `query!` macro and a lower-level column API.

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

## Getting started

Requirements: Rust 1.94 or newer, and SQLite or PostgreSQL.

Install the CLI:

```bash
cargo install rusma-cli --version 0.1.0-rc.2
```

Create a project, generate Rust code, and apply the schema:

```bash
rusma init --provider sqlite
# edit prisma/schema.prisma
rusma generate
rusma migrate dev --name init
```

`rusma init` creates `prisma/schema.prisma`, `rusma.toml`, and `.env`. `rusma generate` writes the generated files to `src/rusma/`; commit them so normal `cargo build` and `cargo check` work without running the CLI again.

Add the runtime and an async runtime to `Cargo.toml`:

```toml
[dependencies]
rusma = "0.1.0-rc.2"
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
```

Include the generated module and use it from `src/main.rs`:

```rust
mod rusma;

use rusma::*;

#[tokio::main]
async fn main() -> rusma::Result<()> {
    let db = Client::new("sqlite:./dev.db").await?;

    let user = db
        .user()
        .create(UserCreateInput {
            email: "ada@example.com".into(),
            ..Default::default()
        })
        .exec()
        .await?;

    let users = rusma::query!(db.user.find_many {
        where: { email: { contains: "@example.com" } },
        orderBy: { createdAt: desc },
    })
    .await?;

    println!("created {}; found {}", user.email, users.len());
    Ok(())
}
```

The generated module re-exports the runtime API, including `query!`, so `use rusma::*;` covers both generated types and runtime helpers. Rename the module in `rusma.toml` if your crate already uses the name `rusma` for something else.

## Embedded migrations

Embed migration SQL with `include_str!` and apply it at startup without the CLI:

```rust
const MIGRATIONS: &[rusma::migrate::Migration<'static>] = &[rusma::migrate::Migration::new(
    "20261227120000_init",
    include_str!("../prisma/migrations/20261227120000_init/migration.sql"),
)];

let applied = rusma::migrate::apply(&db, MIGRATIONS).await?;
for id in applied {
    println!("applied {id}");
}
```

The runtime API and `rusma migrate` share history, checksums, and locks. SQLite migrations serialize with `BEGIN IMMEDIATE` and retry through `Error::MigrationLocked`; PostgreSQL uses an advisory lock. See [Migrations and introspection](docs/migrations.md) for transaction restrictions and concurrency details.

More guides:

- [Getting started](docs/getting-started.md)
- [Querying](docs/queries.md)
- [Schema and CLI](docs/schema-and-cli.md)
- [Migrations and introspection](docs/migrations.md)

## What works

- Prisma 7 schema syntax for models, relations, indexes, native types, defaults, and enums.
- Single-field and composite unique criteria (`@unique`, `@@unique`, `@@id`) in generated unique inputs.
- Enum scalar fields. PostgreSQL creates a native enum type; SQLite stores the labels as `TEXT`. Generated enums expose `as_str()`, `Display`, `Default`, and `FromStr`.
- PostgreSQL `DateTime @db.Date` and `DateTime @db.Time`, mapped to `rusma::Date` and `rusma::Time`.
- Named relations, including multiple relations between the same pair of models and named self-relations.
- `rusma::query!` with Prisma-shaped `where`, `orderBy`, `include`, `select`, `omit`, `create`, `update`, `upsert`, and `createMany`.
- The column API (`user::email().contains(...)`, `and`, `or`, `not`, `include(user::posts())`) over the same query builders.
- `find_many`, `find_first`, `find_unique`, `create`, `create_many`, `update`, `update_many`, `upsert`, `delete`, `delete_many`, and `count`.
- One level of `include` for list and to-one relations, plus `select`/`omit` projections that return a generated local struct.
- Interactive transactions, raw queries with bound parameters, and `ClientOptions` pool tuning, including SQLite busy timeout and synchronous mode.
- Embedded runtime migrations through `rusma::migrate::apply`, with the same history and locking as the CLI.
- `Client::close` for explicit pool shutdown; closing any clone closes the shared pool and waits for checked-out connections.
- SQLite and PostgreSQL runtime tests, including SQL injection and LIKE-pattern tests. PostgreSQL scalar arrays (`String[]`, `Int[]`, `Boolean[]`, and others) are supported.
- Client-side `uuid()`, `uuid(7)`, `cuid()`, `cuid(2)`, `nanoid()`, and `nanoid(n)` defaults without extra dependencies.
- Migration commands (`migrate dev`, `deploy`, `status`, `reset`), `db push`, `db pull`, and `import sql`.
- A formatter (`rusma fmt`) and schema checker (`rusma check`) with `RUSxxxx` diagnostics.

Not supported yet:

- Enum lists (`Role[]`) and `@db.Timetz`; validation rejects them.
- Implicit many-to-many relations. Use an explicit join model with `@relation(fields: ..., references: ...)`.
- `relationMode = "prisma"` and datasource `extensions`.
- `aggregate`, `group_by`, `distinct`, and cursor pagination.
- Nested writes, nested includes beyond one level, and to-one relation filters.
- Multi-file schemas, views, and composite types.
- MySQL, MongoDB, SQL Server, and CockroachDB.
- Destructive schema changes in migrations.
- `prisma.config.ts`; configuration comes from `rusma.toml`, environment variables, and `.env`.

## Query examples

Prisma-shaped reads and projections through the macro:

```rust
let emails = rusma::query!(db.user.find_many {
    select: { id: true, email: true },
    orderBy: { id: asc },
})
.await?;
```

The lower-level column API:

```rust
use rusma::{and, not, or};

let users = db
    .user()
    .find_many()
    .filter(user::email().contains("@example.com"))
    .filter(user::posts().some(post::published().eq(true)))
    .filter(not(user::name().eq("Banned")))
    .order_by(user::created_at().desc())
    .take(20)
    .include(user::posts())
    .exec()
    .await?;

let count = db
    .user()
    .count()
    .filter(and([
        user::email().ends_with("@example.com"),
        or([user::name().eq("Alice"), user::name().eq("Bob")]),
    ]))
    .exec()
    .await?;
```

The generated typed builders are also public:

```rust
let users = db
    .user()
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

`where` accepts `AND`, `OR`, `NOT`, relation `some`/`every`/`none`, comparison operators, `in`/`notIn`, `isNull`, and string operators. String filters escape `%`, `_`, and `\`, so `contains: "50%"` matches a literal percent sign.

For latency-sensitive loops, check out one connection and reuse it:

```rust
let conn = db.connection().await?;
for id in ids {
    let user = conn.user().find_unique(UserWhereUniqueInput::id(id)).exec().await?;
}
```

## API notes

- `0.1.0-rc.2` is a release candidate. Pin the exact version until 1.0; the public API can still change between release candidates.
- Runtime enums (`Error`, `Param`, `NullType`, `SortOrder`, `QueryMode`, `PgSslMode`, `SqliteSynchronous`, `RelationKind`, `Dialect`, `Row`) are `#[non_exhaustive}`. Match them with a wildcard arm.
- `ClientOptions` is `#[non_exhaustive]`; build it from `ClientOptions::new()` or `default()` with `with_*` methods. `rusma_codegen::Options` is also `#[non_exhaustive]`; use `Options::new()` and `single_file(bool)`.
- Generated `*CreateInput` structs implement `Default` for struct-update syntax. Fields Prisma marks as required without a default receive placeholders (`String::new()`, zero numbers, `false`, `Utc::now()`, `Json::Null`, `Uuid::nil()`, `Vec::new()`). `query!` rejects omitted required fields at compile time; direct callers should set required fields explicitly.
- Generated files contain `RUSMA_GENERATED_VERSION`; the runtime exports `RUSMA_VERSION`. Regenerate `src/rusma/` with the matching `rusma` version when upgrading.
- `Error::Database` wraps `sqlx::Error`; unique, foreign-key, and not-null variants keep the original sqlx error as `source()`.
- Model fields named `and`, `or`, or `not` are rejected by code generation because generated `WhereInput` structs reserve those names for boolean filter groups. Rename or map the field.
- Identifiers come from the schema and are quoted; values are always bound parameters. Raw SQL is marked with `sqlx::AssertSqlSafe`, so do not interpolate user input into the SQL string.

## Development and benchmarks

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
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

Benchmark commands and results are in [`docs/benchmarks/README.md`](docs/benchmarks/README.md).

## License

MIT OR Apache-2.0.
