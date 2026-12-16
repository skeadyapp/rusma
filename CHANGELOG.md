# Changelog

## Unreleased (pre-1.0)

### Added

- Named multi-relation support: relation sides pair by `@relation("Name")`, including named self-relations; ambiguous unnamed relations and duplicate inverse relation names are rejected with `RUS0142`.
- Single-field `@@unique` and `@@id` criteria in `WhereUniqueInput`.
- Rust identifier collision detection before code generation.
- Generated `RUSMA_GENERATED_VERSION` and runtime `RUSMA_VERSION` constants.
- `RUSMA_SCHEMA` support in the CLI, matching `query!`.
- PostgreSQL and SQLite regressions for named relations, UUID macro literals, composite unique macro lookups, and oversized `IN`/`NOT IN` lists.

### API contract notes

- Generated `*CreateInput` structs keep `Default` for 1.x struct-update syntax. Required fields without defaults receive documented placeholder values (`String::new()`, `0`, `false`, `Utc::now()`, `Json::Null`, `Uuid::nil()`, `Vec::new()`). `query!` rejects omitted required fields at compile time; direct callers must provide required fields explicitly.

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

### Removed / Rejected

- PostgreSQL native enum columns and `@db.Date` / `@db.Time` are rejected explicitly by validation and introspection (`RUS0112`, `RUS0143`). Use `String` and `DateTime`.
- Enum fields are no longer accepted for PostgreSQL; enum blocks still parse and format.
