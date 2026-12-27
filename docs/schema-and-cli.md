# Schema and CLI

`rusma` reads a single `schema.prisma`, validates it, and either formats it or generates Rust code and migrations. Prisma 7 syntax is the target.

## Configuration

Defaults:

- Schema: `prisma/schema.prisma`
- Generated code: `src/rusma/`
- Migration history table: `_rusma_migrations`

`rusma.toml` at the project root:

```toml
schema = "prisma/schema.prisma"

[generate]
out = "src/rusma"

[database]
url = "${DATABASE_URL}"
max_connections = 10
acquire_timeout_secs = 30
test_before_acquire = false
sqlite_synchronous = "full"
# sslmode = "verify-full"
# ssl_root_cert = "certs/ca.pem"
```

- Paths in `rusma.toml` must stay inside the project. `..` and absolute paths are rejected.
- Unknown sections and keys are errors.
- `RUSMA_SCHEMA` overrides the schema path for the CLI and for `query!`.
- `--schema` overrides `RUSMA_SCHEMA` for one CLI command.
- `.env` is loaded for CLI commands. Existing environment variables take precedence.
- `${VAR}` references in `rusma.toml` expand from the environment or `.env`.

For SQLite, `sqlite_synchronous` accepts `full`, `normal`, or `off`. `off` can corrupt the database on power loss; `normal` is the usual pairing with WAL mode.

For PostgreSQL TLS, `sslmode` accepts the libpq values `disable`, `allow`, `prefer`, `require`, `verify-ca`, and `verify-full`. Only `verify-ca` and `verify-full` check the certificate. Set `verify-full` for remote databases. Without an explicit mode, the URL's `sslmode` applies, and sqlx defaults to `prefer`.

## Schema support

Accepted top-level blocks: `datasource`, `generator`, `model`, and `enum`. `view` and `type` parse but code generation rejects them. All `generator` blocks are parsed and ignored. `prisma.config.ts` is not read.

Attributes handled by the generator and validator:

- `@id`, `@@id`, `@unique`, `@@unique`
- `@default`: literals, `autoincrement()`, `now()`, `uuid()`, `uuid(7)`, `cuid()`, `cuid(2)`, `nanoid()`, `nanoid(n)`, `dbgenerated("...")`
- `@relation`, including named relations, `fields`, `references`, `onDelete`, and `onUpdate`
- `@map`, `@@map`
- `@@index`
- `@updatedAt`
- Native types such as `@db.VarChar(255)`, `@db.Uuid`, `@db.Date`, and `@db.Time`

Accepted referential actions: `Cascade`, `Restrict`, `NoAction`, `SetNull`, `SetDefault`.

`///` doc comments survive formatting and are emitted as Rust doc comments on generated items. `//` comments survive formatting.

### Type mapping

| Prisma | Rust |
| --- | --- |
| `String` | `String` |
| `String @db.Uuid` | `rusma::Uuid` |
| `Int` | `i32` |
| `BigInt` | `i64` |
| `Float` | `f64` |
| `Decimal` | `rusma::Decimal` |
| `Boolean` | `bool` |
| `DateTime` | `rusma::DateTime<rusma::Utc>` |
| `DateTime @db.Date` | `rusma::Date` (PostgreSQL) |
| `DateTime @db.Time` | `rusma::Time` (PostgreSQL) |
| `Json` | `rusma::Json` |
| `Bytes` | `Vec<u8>` |
| `Uuid` | `rusma::Uuid` |
| `T?` | `Option<T>` |
| `T[]` | `Vec<T>` (PostgreSQL) |

Enums generate a Rust enum with `as_str()`, `FromStr`, `Display`, and `Default`. PostgreSQL creates a native enum type; SQLite stores the labels as `TEXT`. Enum lists are rejected.

### Validation

Diagnostics include `file:line:col` and a `RUSxxxx` code when a source location exists. `rusma check` runs the same checks as `rusma generate` plus formatting, so a schema that fails generation also fails check.

Validation rejects unsupported features instead of dropping them, including:

- enum lists and `@db.Timetz`
- `@db.Date` / `@db.Time` on SQLite
- multiple primary-key declarations, keys on relation or list fields, optional fields in `@@id`
- empty or duplicate key blocks, duplicate unique criteria or constraint names
- unknown datasource keys, `@@schema`, and `@@fulltext`
- unsupported attribute arguments
- `relationMode = "prisma"` (emulated relations) and datasource `extensions`
- implicit many-to-many relations
- `@ignore` / `@@ignore`
- Rust identifier collisions, or model fields named `and`, `or`, or `not`

`relationMode = "foreignKeys"` is accepted because it matches Rusma's real foreign-key behavior.

## CLI commands

```text
rusma init [--provider sqlite|postgresql]
rusma generate [--schema PATH] [--out DIR]
rusma fmt [--check] [--schema PATH]
rusma check [--prisma] [--schema PATH]
rusma migrate dev --name NAME [--schema PATH] [--database-url URL]
rusma migrate deploy [--database-url URL]
rusma migrate status [--database-url URL]
rusma migrate reset --yes [--schema PATH] [--database-url URL]
rusma db push [--schema PATH] [--database-url URL]
rusma db pull [--schema PATH] [--database-url URL]
rusma import sql FILE [--provider sqlite|postgresql] [--out PATH]
rusma version
rusma help
```

`generate` and `gen` are aliases; so are `fmt` and `format`.

Value flags (`--schema`, `--out`, `--name`, `--provider`, `--database-url`) require a non-empty value. A missing value or a following flag exits with code 2. Paths given to `--schema` and `--out` cannot resolve to the project root.

`generate` writes all files only after validation and code generation succeed. It stages `.rs.tmp` files and renames them into place; if a rename fails, remaining temp files are removed and already-replaced files are reported.

`fmt --check` exits 1 when formatting is needed. Otherwise formatting failures exit 2 or 3 as appropriate.

`check --prisma` also runs `prisma validate --schema PATH`. It exits 2 when `prisma` cannot be launched and 3 when Prisma rejects the schema. On Windows, `prisma.cmd` and `prisma.bat` on `PATH` are run through `cmd.exe`.

### Exit codes

| Code | Meaning |
| --- | --- |
| 0 | Success |
| 1 | Formatting check failed or unknown command |
| 2 | Usage, configuration, or I/O error |
| 3 | Schema or code generation error |
| 4 | Database connection error |
| 5 | Migration or introspection failure |

## Generated code

```rust
// @generated by rusma. Do not edit.
```

Generated files contain `RUSMA_GENERATED_VERSION`; the runtime exports `RUSMA_VERSION`. When upgrading `rusma`, regenerate and commit `src/rusma/` with the matching CLI version.

`*CreateInput` structs implement `Default`. Required fields without a database or client default use placeholder values (`""`, `0`, `false`, `Utc::now()`, `Json::Null`, `Uuid::nil()`, `Vec::new()`) so struct-update syntax works. `query!` rejects omitted required fields at compile time; direct callers should set them explicitly.
