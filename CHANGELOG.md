# Changelog

## 0.1.0-rc.2 - 2026-12-30

### Added

- `rusma::migrate::{Migration, apply}` for applying embedded migration SQL with `include_str!` at startup. `apply` works with the runtime `Client` and generated client wrappers, applies migrations in ascending ID order, and returns only the IDs applied by that call.
- Serialized runtime migrations: SQLite takes the write lock with `BEGIN IMMEDIATE`, and PostgreSQL takes a transaction-scoped advisory lock before reading history. Concurrent clients wait for each other and skip migrations already applied.
- `Error::MigrationLocked` for SQLite busy-family errors while starting a migration transaction, so callers can retry after another process finishes. SQL failures inside migrations remain `Error::Migration`.
- `ClientOptions::with_sqlite_busy_timeout` (default five seconds) applied to every pooled SQLite connection through `SqliteConnectOptions`.
- `Client::close` and generated client `close()` for explicit pool shutdown. Closing clears the shared pool for every clone and waits for running queries, transactions, and checked-out connections. The generated client also exposes `close()`.
- Runtime history validation detects unknown applied IDs, non-contiguous history, and checksum mismatches, including when every embedded migration is already applied. Legacy 16-character FNV-1a checksums are upgraded inside the locked transaction.
- CLI regressions cover `migrate deploy` rejecting a newer database and two `migrate deploy` processes applying migrations once.

### Changed

- `rusma migrate deploy` and `rusma migrate dev` now use the runtime migration engine, sharing SQL splitting, checksums, history validation, and transactions with `rusma::migrate::apply`. CLI migration failures exit with code 5.
- `migrate dev` joins the full on-disk migration list before applying and removes only the directory written by that run when applying fails.
- Runtime migration docs state that every migration runs inside a transaction: SQLite `VACUUM` and transaction-incompatible `PRAGMA`s, and PostgreSQL `CREATE INDEX CONCURRENTLY`, are unsupported in migration files.
- SQLite connection options (`foreign_keys`, WAL for writable files, synchronous mode, and busy timeout) apply to every pooled connection, including connections created after startup.

## 0.1.0-rc.1 - 2026-12-27

### Added

- Native enums. PostgreSQL creates a real enum type (`CREATE TYPE`); SQLite stores the labels as `TEXT`. Enum values are scalar and optional only; lists are rejected (`RUS0112`). Generated code derives `Display`, `FromStr`, and `Default`, and `as_str()` returns the `@map` database label while `@@map` names the database type.
- PostgreSQL `DateTime @db.Date` and `DateTime @db.Time`, mapped to `rusma::Date` and `rusma::Time`. `@db.Timetz` and `Date`/`Time` on SQLite are rejected (`RUS0143`, `RUS0109`).
- `rusma::Param::Enum`/`NullEnum`, `Param::Date`/`Time`, matching `NullType` variants, row getters, and `DateColumn`/`TimeColumn` filters.
- Named multi-relation support: relation sides pair by `@relation("Name")`, including named self-relations; ambiguous unnamed relations and duplicate inverse relation names are rejected with `RUS0142`.
- Single-field `@@unique` and `@@id` criteria in `WhereUniqueInput`.
- Rust identifier collision detection before code generation.
- Generated `RUSMA_GENERATED_VERSION` and runtime `RUSMA_VERSION` constants.
- `RUSMA_SCHEMA` support in the CLI, matching `query!`.
- PostgreSQL and SQLite regressions for named relations, UUID macro literals, composite unique macro lookups, and oversized `IN`/`NOT IN` lists.
- Validation diagnostics `RUS0144`-`RUS0157`: multiple primary keys, non-scalar/list key targets, optional `@@id` fields, empty or duplicate key blocks, duplicate unique criteria or constraint names, unknown datasource keys, `@@schema`/`@@fulltext`, unsupported attribute arguments, emulated `relationMode = "prisma"`, datasource `extensions`, and implicit many-to-many relations. `relationMode = "foreignKeys"` is accepted.
- `db pull` and `import sql` run `rusma_codegen::check` after schema validation and before formatting, backup, or writing, so schemas that cannot generate code exit 3 without touching files.
- `rusma_codegen::check` and `rusma check` now run every codegen check without writing files; shared `rusma-schema::config` parsing aligns the CLI and `query!` macro on `rusma.toml`, `.env`, and path rules.
- CLI regression tests for missing flag values, project-root path rejection, non-overwriting `.bak`/`.bak.N` backups, atomic writes, partial `generate` cleanup, SQLite view reset, `import sql` schema qualifiers and unclosed tables, and a Windows `prisma.cmd` shim.
- Large-trigger `split_sql` linear-time regression test.

### Compatibility notes

- Generated `*CreateInput` structs implement `Default` for struct-update syntax. Required fields without defaults receive placeholder values (`String::new()`, `0`, `false`, `Utc::now()`, `Json::Null`, `Uuid::nil()`, `Vec::new()`). `query!` rejects omitted required fields at compile time; direct callers must provide required fields explicitly.
- The generated root module re-exports the runtime API and `query!`, so the default `src/rusma` module works with `use rusma::*;` without colliding with the `rusma` crate name.

### Changed

- `query!` converts `String @db.Uuid` string literals to `rusma::Uuid` and resolves composite unique names for `find_unique`, `update`, `delete`, and `upsert`.
- PostgreSQL `NOT IN` lists use `<> ALL($1)` above 32 values; SQLite lists above 30,000 values return `Error::InvalidQuery`.
- `migrate status` resolves SQLite URLs (`sqlite:`, `sqlite://`, `file:` URIs, and bare paths) with sqlx's own parser, opens read-only, and does not create `_rusma_migrations` or a database file.
- PostgreSQL `db pull` excludes `_rusma_migrations` and `_prisma_migrations`.
- Migration diff warns about foreign-key action changes, index definition changes, and removed columns, tables, indexes, constraints, and foreign keys.
- Runtime enums are `#[non_exhaustive]`; `ClientOptions` and `rusma_codegen::Options` use builders; constraint variants keep the sqlx error as `source()`.
- `rusma.toml` rejects unknown sections/keys; `shadow_url` was removed.
- `import sql` skips dollar-quoted and non-table statements instead of failing the file.
- Trigger splitting tracks nested `CASE ... END` blocks.
- `migrate dev` refuses to reuse an existing timestamped migration directory; FNV-1a 16-character migration checksums are upgraded to SHA-256 on deploy.
- `check --prisma` fails when `prisma` is unavailable; `import sql` rejects unknown providers; `init` reports `.env` write errors.
- `check --prisma` exits 2 when `prisma` cannot be launched (exit 3 stays for validation failures) and invokes `prisma.cmd`/`prisma.bat` through `cmd.exe` on Windows with quoting that preserves spaces in the PATH directory and schema path.
- `db pull` introspects SQLite read-only and fails when the database file is missing; `migrate deploy` and `migrate reset` also require an existing SQLite file instead of creating an empty database.
- `db pull`, `import sql`, and `fmt` replace files atomically; schema backups use the first free `.bak`, `.bak.1`, ... name and abort the write when the backup fails.
- `generate` removes staged `.rs.tmp` files after a rename failure and reports files that were already replaced.
- `migrate reset --yes` on PostgreSQL drops only base tables in `public` instead of recreating the schema; SQLite reset drops views as well as tables.
- `import sql` accepts an optional `public.` qualifier on tables, indexes, and foreign-key targets, rejects other schemas explicitly, rejects unclosed `CREATE TABLE` statements, and validates the generated schema before writing.
- `split_sql` scans bytes and tracks trigger depth incrementally, avoiding quadratic rescanning on large trigger bodies.
- `query!` rejects invalid `mode` values at expansion time with a `syn::Error` and shares the CLI's config/schema path resolution.

### Removed / Rejected

- Multiple primary-key declarations, keys on relation/list fields, optional `@@id` fields, duplicate unique criteria/names, unknown datasource keys, `@@schema`/`@@fulltext`, unsupported attribute arguments, `relationMode = "prisma"`, datasource `extensions`, and implicit many-to-many relations are rejected instead of silently generating or migrating them. Use an explicit join model for many-to-many and create extensions outside Rusma migrations.
- Enum lists (`RUS0112`), `@db.Timetz` (`RUS0143`), and `@db.Date`/`@db.Time` on SQLite (`RUS0109`) are rejected.
