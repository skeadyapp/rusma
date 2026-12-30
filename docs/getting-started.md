# Getting started

## Requirements

- Rust 1.94 or newer
- SQLite or PostgreSQL 16 (the CI target)

## Install the CLI

```bash
cargo install rusma-cli --version 0.1.0-rc.2
```

The package is `rusma-cli`; the installed binary is `rusma`.

## Create a project

From an empty Rust project or crate root:

```bash
rusma init --provider sqlite
```

This creates three files without overwriting existing ones:

- `prisma/schema.prisma` with a starter `User` model
- `rusma.toml` with `[generate]` and `[database]` sections
- `.env` with `DATABASE_URL`

Use `--provider postgresql` for PostgreSQL.

## Schema to Rust

Edit `prisma/schema.prisma`, then run:

```bash
rusma check
rusma generate
rusma migrate dev --name init
```

`rusma check` parses, validates, runs the code generation checks, and verifies formatting. `rusma generate` writes these files under `src/rusma/` by default:

```text
src/rusma/
├── mod.rs
├── models.rs
├── inputs.rs
└── sql.rs
```

The files are plain Rust and should be committed. Add the module to your crate:

```rust
mod rusma;

use rusma::*;
```

For a library crate, use `pub mod rusma;` if downstream code needs the generated types.

The generated root module re-exports the runtime API (`Client`, `Error`, filters, helper functions, and `query!`) alongside the generated types. That is why `use rusma::*;` works even though the module has the same name as the runtime crate.

## Runtime migrations

To apply migrations without the CLI, embed the SQL and call `rusma::migrate::apply` before using the database:

```rust
use rusma::migrate::Migration;

const MIGRATIONS: &[Migration<'static>] = &[Migration::new(
    "20261227120000_init",
    include_str!("../prisma/migrations/20261227120000_init/migration.sql"),
)];

let applied = rusma::migrate::apply(&db, MIGRATIONS).await?;
```

The CLI and runtime API use the same `_rusma_migrations` history, checksums, and locks. Migrations run in ascending ID order, one transaction each, and `apply` returns only the IDs applied by that call. See [Migrations and introspection](migrations.md) for concurrency, retries, and transaction restrictions.

## Dependencies

In the application crate:

```toml
[dependencies]
rusma = "0.1.0-rc.2"
tokio = { version = "1", features = ["rt-multi-thread", "macros"] }
```

`rusma` enables the `query!` macro and PostgreSQL TLS by default. If you only call generated builders, disable default features and turn on only what you need:

```toml
rusma = { version = "0.1.0-rc.2", default-features = false }
```

Available features:

- `macros`: exports `query!`
- `tls`: PostgreSQL TLS through rustls with bundled roots

## Connect and query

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

    let found = db
        .user()
        .find_unique(UserWhereUniqueInput::id(user.id))
        .exec()
        .await?;

    println!("{:?}", found.map(|user| user.email));
    Ok(())
}
```

`Client::new` uses default pool settings. Use `Client::new_with_options` with a `ClientOptions` builder when you need different pool limits, idle ping interval, SQLite synchronous mode, SQLite busy timeout, or PostgreSQL TLS settings:

```rust
use std::time::Duration;
use rusma::{Client, ClientOptions, SqliteSynchronous};

let options = ClientOptions::new()
    .with_max_connections(20)
    .with_acquire_timeout(Duration::from_secs(10))
    .with_idle_ping_after(Duration::from_secs(60))
    .with_sqlite_synchronous(SqliteSynchronous::Normal)
    .with_sqlite_busy_timeout(Duration::from_secs(5));

let db = Client::new_with_options("sqlite:./dev.db", options).await?;
```

For sequential latency-sensitive work, hold one pooled connection:

```rust
let conn = db.connection().await?;
let user = conn.user().find_unique(UserWhereUniqueInput::id(1)).exec().await?;
```

`Client` clones share one connection pool. Call `db.close().await` before switching workspaces or exiting: it closes the pool for every clone, and later queries through those clones fail. Closing waits for running queries, transactions, and connections checked out with `connection()` to finish or drop, so stop background work first and await `close` with a timeout. Dropping the last clone also closes the pool, but explicit close releases file locks promptly on Windows.

## Next steps

- [Querying](queries.md)
- [Schema and CLI](schema-and-cli.md)
- [Migrations and introspection](migrations.md)
