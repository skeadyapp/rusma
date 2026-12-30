# Migrations and introspection

Rusma does not shell out to the Prisma migration engine. It introspects the live database, diffs the schema, writes SQL, and applies it.

## Files and history

```text
prisma/migrations/
└── 20261227120000_init/
    └── migration.sql
```

History is stored in `_rusma_migrations(id, checksum, applied_at)`. `id` is the migration directory name. `checksum` is the lowercase SHA-256 hex digest of the SQL file with trailing whitespace trimmed. A 16-character FNV-1a checksum written by an earlier build is accepted when it matches and rewritten as SHA-256 on deploy.

Checksums protect applied migrations. If a file changes after it was applied, `migrate deploy` refuses to continue.

## Runtime migrations

Applications can apply the same migration files without the CLI. Embed the SQL with `include_str!` and call `rusma::migrate::apply` at startup:

```rust
use rusma::migrate::Migration;

const MIGRATIONS: &[Migration<'static>] = &[
    Migration::new(
        "20261227120000_init",
        include_str!("../prisma/migrations/20261227120000_init/migration.sql"),
    ),
    Migration::new(
        "20261227120001_add_posts",
        include_str!("../prisma/migrations/20261227120001_add_posts/migration.sql"),
    ),
];

let applied = rusma::migrate::apply(&db, MIGRATIONS).await?;
for id in applied {
    println!("applied {id}");
}
```

The CLI and the runtime API share `_rusma_migrations`, checksum rules, and locking, so both can run migrations against the same database. `apply` accepts the runtime `Client` or a generated client wrapper.

Migrations run in ascending ID order. Empty or duplicate IDs fail before the database is touched. Each migration has its own transaction containing history lookup, validation, SQL execution, and the history insert. The return value lists only IDs applied by that call; IDs already applied, including by another process, are omitted. A failed migration rolls back only its own transaction, while earlier migrations stay applied, so a retry resumes where it stopped.

Every call validates the full history before applying anything. An applied ID missing from the embedded list, a gap in the applied prefix, or a checksum mismatch returns `Error::Migration`. A 16-character FNV-1a checksum from an earlier release is accepted when it matches and rewritten as SHA-256 in the same transaction. Validation also runs when all embedded migrations are already applied. An empty migration list leaves the database untouched, and the history table is created only when the first pending migration is applied.

SQLite runs each migration transaction with `BEGIN IMMEDIATE`, taking the write lock before reading history. A second client waits up to the SQLite busy timeout, then re-reads history and skips migrations applied by the first client. The default busy timeout is five seconds; change it with `ClientOptions::with_sqlite_busy_timeout`:

```rust
use std::time::Duration;

let options = ClientOptions::new().with_sqlite_busy_timeout(Duration::from_millis(500));
let db = Client::new_with_options("sqlite:./app.db", options).await?;
```

If the busy timeout expires while starting the transaction, `apply` returns `Error::MigrationLocked`; retry after the other process finishes. SQL failures inside a migration remain `Error::Migration`, including lock errors raised while running migration SQL.

PostgreSQL takes a transaction-scoped advisory lock before reading history and releases it on commit or rollback. Waiting for that lock has no timeout.

Every migration statement runs inside a transaction. SQLite `VACUUM` and `PRAGMA` statements that require autocommit, such as `PRAGMA foreign_keys`, cannot be used in migration files. PostgreSQL statements that cannot run inside a transaction, such as `CREATE INDEX CONCURRENTLY`, are also unsupported. Put SQLite pragmas in `ClientOptions` or the connection URL instead.

## Commands

### `migrate dev --name NAME`

1. Introspects the live database.
2. Builds the desired tables from the schema.
3. Writes a new timestamped migration directory.
4. Applies all embedded on-disk migrations through the runtime engine.
5. Records applied migrations in `_rusma_migrations`.

`NAME` defaults to `migration`. If there are no changes, nothing is written. If applying fails, the migration directory written by that run is removed so a later deploy does not pick up an unapplied migration.

### `migrate deploy`

Loads every directory under `prisma/migrations/` and applies it through the runtime engine. It validates the full history, so an applied migration that is no longer on disk, a gap, or a modified file fails with exit code 5 instead of being ignored. It does not create or alter the schema from the current `schema.prisma`, and does not write new migrations.

### `migrate status`

Read-only. Prints applied and pending migration directories. It does not create a SQLite database file.

### `migrate reset --yes`

Drops schema objects and clears migration history. Without `--yes`, it refuses to run.

- SQLite: drops user views first, then tables with foreign keys deferred.
- PostgreSQL: drops base tables in `public` inside a transaction, including `_rusma_migrations`, and drops the schema's enum types so the next migration can create them again. Unrelated views, functions, extensions, ownership, and grants are left alone.

### `db push`

Applies the diff from the current schema directly in one transaction, without writing migration history. Useful for prototypes and throwaway databases.

### `db pull`

Introspects the database and replaces `prisma/schema.prisma`.

- PostgreSQL: reads `information_schema` and `pg_catalog`; skips `_rusma_migrations` and `_prisma_migrations`.
- SQLite: reads `sqlite_master` read-only. A missing database file is an error, not an empty database.
- Foreign keys become relation fields, including back-relations. Nullable foreign keys produce optional relation fields.
- Tables without a primary or unique key get `@@unique` over all columns so the schema validates.
- Non-unique indexes become `@@index`. Standalone unique indexes become `@@unique`. Names that differ from Prisma's default are kept with `map:`.
- PostgreSQL enums become `enum` blocks with `@map` labels. `DATE` and `TIME` columns become `DateTime @db.Date` and `DateTime @db.Time`.
- PostgreSQL array columns keep their element type, such as `String[]` or `String[] @db.Uuid`.
- Partial and expression indexes cannot be represented in a Prisma schema and are skipped.

Before writing, `db pull` validates the generated schema and runs `rusma_codegen::check`. A failure exits 3 without touching the schema.

Existing schema files are backed up to the first free name: `schema.prisma.bak`, then `.bak.1`, `.bak.2`, and so on. Existing backups are never overwritten. The replacement is written through a temporary file and renamed.

### `import sql FILE`

Converts `CREATE TABLE` and `CREATE INDEX` statements from a SQL dump into a Prisma schema. It never executes the SQL.

```bash
rusma import sql schema.sql --provider postgresql
rusma import sql schema.sql --provider postgresql --out prisma/schema.prisma
```

Supported SQL subsets:

- `CREATE TABLE` with column types, `NOT NULL`, defaults, primary keys, unique constraints, and inline or table-level `REFERENCES`
- `CREATE INDEX`, including `DESC` and operator classes
- PostgreSQL `CREATE TYPE ... AS ENUM`, `DATE`, and `TIME`
- An optional `public.` qualifier on tables, index targets, and `REFERENCES`; other schemas are rejected
- Trigger bodies in dumps are skipped while splitting statements; an unclosed `CREATE TABLE` is an error

`--out` defaults to the configured schema path. The generated schema is validated and code-generation checked before it replaces the target; the same backup and atomic-rename rules apply.

## What the diff does and does not do

The diff creates missing tables, columns, indexes, enum types, and primary keys. It does not drop existing objects and does not apply every kind of change. It prints warnings for:

- unique constraints on existing tables
- new foreign keys
- foreign-key referential-action changes
- index definition changes
- primary-key, column type, nullability, and default changes
- columns, tables, indexes, unique constraints, and foreign keys that are no longer in the schema
- enum label changes on existing PostgreSQL enum types (adding, renaming, or reordering requires rewriting the type)

For those cases, write SQL manually and place it in a migration directory, or reset a disposable database.

## Destructive operations and approval

`migrate reset --yes` and direct SQL in migration files can drop data. Review generated SQL before running it against production data.

Rusma migration statements are built from validated schema identifiers and quoted before execution. `dbgenerated("...")` content is emitted into SQL as-is, so treat an imported dump as code.
