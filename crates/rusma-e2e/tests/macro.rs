//! Prisma-shaped queries through `rusma::query!`.

use rusma::{SortOrder, StringFilter};
use rusma_e2e::generated::*;

async fn database() -> Client {
    let db = Client::new("sqlite::memory:").await.expect("connect");
    db.execute_raw(
        r#"
        CREATE TABLE "User" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "email" TEXT NOT NULL UNIQUE,
            "name" TEXT,
            "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
        );
        CREATE TABLE "Post" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "title" TEXT NOT NULL,
            "body" TEXT,
            "published" BOOLEAN NOT NULL DEFAULT 0,
            "authorId" INTEGER NOT NULL REFERENCES "User"("id") ON DELETE CASCADE
        );
        CREATE TABLE "memberships" (
            "id" INTEGER PRIMARY KEY AUTOINCREMENT,
            "user_id" INTEGER NOT NULL,
            "group_id" INTEGER NOT NULL,
            "role" TEXT NOT NULL,
            UNIQUE ("user_id", "group_id")
        );
        CREATE TABLE "weird""table" (
            "id""; DROP TABLE ""User""; --" INTEGER PRIMARY KEY AUTOINCREMENT,
            "val""ue" TEXT NOT NULL
        );
        "#,
    )
    .await
    .expect("schema");
    db
}

#[tokio::test]
async fn prisma_style_reads() {
    let db = database().await;
    for (index, name) in ["Alice", "Bob", "Carol"].iter().enumerate() {
        db.user()
            .create(UserCreateInput {
                email: format!("user{index}@example.com"),
                name: Some((*name).into()),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
    }
    db.post()
        .create(PostCreateInput {
            title: "Hello".into(),
            author_id: 1,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();

    let users = rusma::query!(db.user.find_many {
        where: {
            email: { contains: "@example.com" },
            or: [
                { name: { equals: "Alice" } },
                { name: { startsWith: "B" } },
            ],
        },
        orderBy: { createdAt: desc },
        take: 10,
        include: { posts: true },
    })
    .await
    .expect("find_many");
    assert_eq!(users.len(), 2);
    assert!(
        users
            .iter()
            .all(|user| user.email.ends_with("@example.com"))
    );

    let alice = rusma::query!(db.user.find_unique {
        where: { email: "user0@example.com" },
    })
    .await
    .expect("find_unique")
    .expect("alice");
    assert_eq!(alice.name.as_deref(), Some("Alice"));

    let count = rusma::query!(db.user.count {
        where: { name: { isNull: false } },
    })
    .await
    .expect("count");
    assert_eq!(count, 3);

    let sliced = rusma::query!(db.user.count {
        where: { name: { isNull: false } },
        take: 2,
        skip: 1,
    })
    .await
    .expect("count slice");
    assert_eq!(sliced, 2);

    let first = rusma::query!(db.user.find_first {
        where: { name: { startsWith: "C" } },
    })
    .await
    .expect("find_first")
    .expect("carol");
    assert_eq!(first.name.as_deref(), Some("Carol"));

    let not_bob = rusma::query!(db.user.find_many {
        where: { not: { name: { equals: "Bob" } } },
        orderBy: { id: asc },
    })
    .await
    .expect("not");
    assert_eq!(not_bob.len(), 2);

    let empty_or = rusma::query!(db.user.find_many {
        where: { or: [] },
    })
    .await
    .expect("empty or");
    assert!(empty_or.is_empty());

    let and_filter = rusma::query!(db.user.find_many {
        where: {
            and: [
                { email: { endsWith: "@example.com" } },
                { name: { in: ["Alice", "Carol"] } },
            ],
        },
        orderBy: { name: "asc" },
    })
    .await
    .expect("and");
    assert_eq!(and_filter.len(), 2);
}

#[tokio::test]
async fn null_filters_map_equals_and_not() {
    let db = database().await;
    db.user()
        .create(UserCreateInput {
            email: "named@example.com".into(),
            name: Some("Named".into()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.user()
        .create(UserCreateInput {
            email: "unnamed@example.com".into(),
            name: None,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();

    let named = rusma::query!(db.user.find_many {
        where: { name: { not: null } },
    })
    .await
    .expect("not null");
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].email, "named@example.com");

    let unnamed = rusma::query!(db.user.find_many {
        where: { name: { equals: null } },
    })
    .await
    .expect("equals null");
    assert_eq!(unnamed.len(), 1);
    assert_eq!(unnamed[0].email, "unnamed@example.com");
}

#[tokio::test]
async fn prisma_style_select_and_omit() {
    let db = database().await;
    for (index, name) in ["Alice", "Bob"].iter().enumerate() {
        db.user()
            .create(UserCreateInput {
                email: format!("user{index}@example.com"),
                name: Some((*name).into()),
                ..Default::default()
            })
            .exec()
            .await
            .unwrap();
    }

    let selected = rusma::query!(db.user.find_many {
        select: { id: true, email: true },
        orderBy: { id: asc },
    })
    .await
    .expect("select");
    assert_eq!(selected.len(), 2);
    assert_eq!(selected[0].id, 1);
    assert_eq!(selected[0].email, "user0@example.com");

    let omitted = rusma::query!(db.user.find_many {
        omit: { createdAt: true },
        orderBy: { id: asc },
        take: 1,
    })
    .await
    .expect("omit");
    assert_eq!(omitted.len(), 1);
    assert_eq!(omitted[0].name.as_deref(), Some("Alice"));

    let one = rusma::query!(db.user.find_unique {
        where: { id: 2 },
        select: { id: true, name: true },
    })
    .await
    .expect("find_unique select")
    .expect("row");
    assert_eq!(one.id, 2);
    assert_eq!(one.name.as_deref(), Some("Bob"));
}

#[tokio::test]
async fn prisma_style_writes() {
    let db = database().await;
    let user = rusma::query!(db.user.create {
        data: { email: "macro@example.com", name: "Macro" },
    })
    .await
    .expect("create");
    assert_eq!(user.name.as_deref(), Some("Macro"));

    let updated = rusma::query!(db.user.update {
        where: { id: user.id },
        data: { name: "Updated" },
    })
    .await
    .expect("update");
    assert_eq!(updated.name.as_deref(), Some("Updated"));

    let upserted = rusma::query!(db.user.upsert {
        where: { email: "macro@example.com" },
        create: { email: "macro@example.com", name: "New" },
        update: { name: "Existing" },
    })
    .await
    .expect("upsert");
    assert_eq!(upserted.name.as_deref(), Some("Existing"));
    assert_eq!(db.user().count().exec().await.unwrap(), 1);

    rusma::query!(db.user.create_many {
        data: [
            { email: "many1@example.com" },
            { email: "many2@example.com" },
        ],
    })
    .await
    .expect("create_many");
    assert_eq!(db.user().count().exec().await.unwrap(), 3);

    let updated_many = rusma::query!(db.user.update_many {
        where: { email: { startsWith: "many" } },
        data: { name: "Bulk" },
    })
    .await
    .expect("update_many");
    assert_eq!(updated_many, 2);

    let deleted = rusma::query!(db.user.delete_many {
        where: { email: { startsWith: "many" } },
    })
    .await
    .expect("delete_many");
    assert_eq!(deleted, 2);

    rusma::query!(db.user.delete {
        where: { id: user.id },
    })
    .await
    .expect("delete");
    assert_eq!(db.user().count().exec().await.unwrap(), 0);
}

#[test]
fn macro_accepts_prisma_style_filters_as_values() {
    let _ = StringFilter::contains("x");
    let _ = SortOrder::Asc;
}

#[tokio::test]
async fn macro_uuid_columns_and_composite_unique_inputs() {
    let db = database().await;
    db.execute_raw(
        r#"
        CREATE TABLE "MacroDoc" (
            "id" TEXT PRIMARY KEY,
            "title" TEXT NOT NULL,
            "name" TEXT NOT NULL,
            "createdAt" DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
            UNIQUE ("createdAt", "name"),
            UNIQUE ("name", "title")
        );
        "#,
    )
    .await
    .unwrap();

    let id = "00000000-0000-4000-8000-000000000001";
    let created = rusma::query!(db.macro_doc.create {
        data: {
            id: "00000000-0000-4000-8000-000000000001",
            title: "T1",
            name: "N1",
            createdAt: "2026-01-02T03:04:05Z",
        },
    })
    .await
    .expect("create uuid row");
    assert_eq!(created.id.to_string(), id);

    let by_id = rusma::query!(db.macro_doc.find_unique {
        where: { id: "00000000-0000-4000-8000-000000000001" },
    })
    .await
    .expect("find by uuid");
    assert_eq!(by_id.expect("row").name, "N1");

    let filtered = rusma::query!(db.macro_doc.find_many {
        where: {
            id: { in: ["00000000-0000-4000-8000-000000000001"] },
            title: { contains: "T" },
            createdAt: { equals: "2026-01-02T03:04:05Z" },
        },
    })
    .await
    .expect("filter uuid");
    assert_eq!(filtered.len(), 1);

    let updated_id = rusma::query!(db.macro_doc.update {
        where: { id: "00000000-0000-4000-8000-000000000001" },
        data: { name: "N2" },
    })
    .await
    .expect("update by uuid");
    assert_eq!(updated_id.name, "N2");

    let by_created = rusma::query!(db.macro_doc.find_unique {
        where: {
            createdAt_name: {
                createdAt: "2026-01-02T03:04:05Z",
                name: "N2",
            },
        },
    })
    .await
    .expect("composite find_unique object");
    assert_eq!(by_created.expect("row").title, "T1");

    let by_created_array = rusma::query!(db.macro_doc.find_unique {
        where: {
            createdAt_name: ["2026-01-02T03:04:05Z", "N2"],
        },
    })
    .await
    .expect("composite find_unique array");
    assert_eq!(by_created_array.expect("row").title, "T1");

    let updated_title = rusma::query!(db.macro_doc.update {
        where: {
            name_title: { name: "N2", title: "T1" },
        },
        data: { title: "T2" },
    })
    .await
    .expect("update by composite unique");
    assert_eq!(updated_title.title, "T2");

    let upserted = rusma::query!(db.macro_doc.upsert {
        where: {
            name_title: { name: "N2", title: "T2" },
        },
        create: {
            id: "00000000-0000-4000-8000-000000000002",
            title: "T2",
            name: "N2",
        },
        update: { title: "T3" },
    })
    .await
    .expect("upsert by composite unique");
    assert_eq!(upserted.title, "T3");

    rusma::query!(db.macro_doc.delete {
        where: {
            createdAt_name: { createdAt: "2026-01-02T03:04:05Z", name: "N2" },
        },
    })
    .await
    .expect("delete by composite unique");
    assert_eq!(db.macro_doc().count().exec().await.unwrap(), 0);
}
