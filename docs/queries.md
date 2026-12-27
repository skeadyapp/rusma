# Querying

Rusma exposes two query layers over the same builders: the `rusma::query!` macro and generated model/column methods. Both execute through the same runtime.

## `query!`

The macro reads the project schema at compile time from `prisma/schema.prisma`, or from the path in `rusma.toml` / `RUSMA_SCHEMA`. It requires the default `macros` feature.

```rust
let users = rusma::query!(db.user.find_many {
    where: {
        email: { contains: "@example.com" },
        posts: { some: { published: true } },
    },
    orderBy: { createdAt: desc },
    take: 20,
    skip: 0,
    include: { posts: true },
})
.await?;
```

Supported operations: `find_many`, `find_first`, `find_unique`, `count`, `create`, `create_many`, `update`, `update_many`, `upsert`, `delete`, and `delete_many`. Prisma's camelCase names such as `findMany` and `orderBy` are accepted too.

Supported clauses:

- `where`: scalar filters, `AND`/`OR`/`NOT`, relation `some`/`every`/`none`, `in`, `notIn`, `isNull`, and string operators (`equals`, `contains`, `startsWith`, `endsWith`, and `mode: insensitive`)
- `orderBy`, `take`, `skip`
- `include` (one level)
- `select` and `omit` on reads
- `data`, `create`, `update` for writes

`select` and `omit` return a generated local struct containing only the requested fields. They cannot be combined with `include`.

`orderBy` accepts one field or an array of fields.

`count` accepts `where`, `take`, and `skip`. The count is taken after slicing.

The macro rejects unknown schema fields, omitted required write fields, and invalid enum, UUID, date, time, or DateTime string literals at compile time. A value or filter expression can be passed through from Rust with `@expression`:

```rust
let cutoff = rusma::Utc::now();
let recent = rusma::query!(db.user.find_many {
    where: { createdAt: { gte: @cutoff } },
})
.await?;
```

## Column API

Every model gets a snake_case column module with functions that return typed column handles:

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

Column handles support `eq`, `ne`, `gt`, `gte`, `lt`, `lte`, `in_`, `not_in`, `is_null`, `is_not_null`, and `asc`/`desc`. String columns support `eq`, `ne`, `contains`, `starts_with`, `ends_with`, the `_insensitive` variants, `in_`, `not_in`, `is_null`, `is_not_null`, and `asc`/`desc`.

`and`, `or`, and `not` compose conditions. `Condition` also has `.and(...)`, `.or(...)`, and `.negate()` methods.

List relations have column helpers with `.some(...)`, `.every(...)`, and `.none(...)`, for example `user::posts().some(post::published().eq(true))`. To-one relation filters are not generated; filter on the foreign-key field instead.

## Typed builders

The generated input structs are public and use `Option` fields with `Default`:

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

`WhereUniqueInput` supports single-field unique criteria and composite criteria. A model field or `@@unique` constraint gets a constructor; a composite criterion gets a constructor that takes each value in order, or you can set its tuple field directly.

Nullable fields in `UpdateInput` distinguish "leave unchanged" from "set to NULL":

```rust
let updated = db
    .user()
    .update(UserWhereUniqueInput::id(user.id))
    .data(UserUpdateInput {
        name: Some(None),
        ..Default::default()
    })
    .exec()
    .await?;
```

## Relations

`include` loads one level of relations. A list relation is `Option<Vec<T>>`; a to-one relation is `Option<Box<T>>`. Fields that were not included are `None`. Composite foreign keys match on every key column, and nullable key parts skip rows with incomplete keys.

Implicit many-to-many relations are rejected by validation. Use an explicit join model:

```prisma
model User {
  id       Int       @id @default(autoincrement())
  memberships Membership[]
}

model Group {
  id       Int       @id @default(autoincrement())
  memberships Membership[]
}

model Membership {
  userId  Int
  groupId Int
  user    User  @relation(fields: [userId], references: [id])
  group   Group @relation(fields: [groupId], references: [id])

  @@id([userId, groupId])
}
```

## Transactions

```rust
let result = db
    .transaction(|tx| async move {
        let user = tx
            .user()
            .create(UserCreateInput {
                email: "tx@example.com".into(),
                ..Default::default()
            })
            .exec()
            .await?;

        tx.post()
            .create(PostCreateInput {
                title: "Written in a transaction".into(),
                author_id: user.id,
                ..Default::default()
            })
            .exec()
            .await?;

        Ok(user.id)
    })
    .await?;
```

The transaction commits when the closure returns `Ok` and rolls back when it returns `Err`.

For manual control, call `as_rusma()` to get the runtime `Client` and start a `Transaction`:

```rust
let tx = db.as_rusma().begin().await?;
tx.query_raw("UPDATE \"User\" SET \"name\" = ? WHERE \"id\" = ?")
    .bind("Ada")
    .bind(1)
    .execute()
    .await?;
tx.rollback().await?;
```

`Transaction` dereferences to the runtime `Client`, so it runs raw queries; typed model delegates such as `tx.user()` are only available through the generated `Client` passed to the `Client::transaction` closure. `commit` and `rollback` consume the transaction.

## Raw SQL

`execute_raw` runs a statement without parameters:

```rust
db.execute_raw("CREATE TABLE ...").await?;
```

Use `query_raw` for bound parameters. Placeholders follow the database dialect: `?` for SQLite and `$1`, `$2`, and so on for PostgreSQL. Never build SQL with user input; pass values with `bind`:

```rust
let id: Option<i64> = db
    .query_raw("SELECT \"id\" FROM \"User\" WHERE \"email\" = ?")
    .bind("ada@example.com")
    .fetch_one()
    .await?;

let affected = db
    .query_raw("UPDATE \"User\" SET \"name\" = ? WHERE \"email\" = ?")
    .bind("Ada")
    .bind("ada@example.com")
    .execute()
    .await?;
```

`fetch_one` returns `Option<T>`. `fetch_all` returns `Vec<T>`. Supported row shapes include scalar types, `Option<T>`, and tuples up to eight columns.

## Errors

`rusma::Error` covers:

- `Database(sqlx::Error)`
- `NotFound`
- `UniqueConstraint { constraint, source }`
- `ForeignKeyConstraint { constraint, source }`
- `NotNullConstraint { column, source }`
- `Config(String)`
- `Migration(String)`
- `InvalidQuery(String)`

`find_unique` and `find_first` return `Option<M>`. `update` and `delete` return `Error::NotFound` when no row matches. `upsert` creates the row when the unique lookup misses, and raw `fetch_one` returns `Option`. Constraint variants keep the sqlx error through `source()`.

Strings in `contains`, `starts_with`, and `ends_with` escape `%`, `_`, and `\`. That means `contains("50%")` matches a literal percent sign, unlike Prisma where `%` is a wildcard.
