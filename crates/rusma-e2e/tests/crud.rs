use rusma::{ListRelationFilter, SortOrder, StringFilter};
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
        CREATE INDEX "Post_authorId_idx" ON "Post"("authorId");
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
async fn creates_reads_updates_and_deletes() {
    let db = database().await;
    let alice = db
        .user()
        .create(UserCreateInput {
            email: "alice@example.com".into(),
            name: Some("Alice".into()),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create user");
    assert!(alice.id > 0);
    assert_eq!(alice.email, "alice@example.com");
    assert_eq!(alice.name.as_deref(), Some("Alice"));

    let found = db
        .user()
        .find_unique(UserWhereUniqueInput::email("alice@example.com"))
        .exec()
        .await
        .expect("find")
        .expect("user");
    assert_eq!(found.id, alice.id);

    let updated = db
        .user()
        .update(UserWhereUniqueInput::id(alice.id))
        .data(UserUpdateInput {
            name: Some(Some("Alice B.".into())),
            ..Default::default()
        })
        .exec()
        .await
        .expect("update");
    assert_eq!(updated.name.as_deref(), Some("Alice B."));

    let count = db.user().count().exec().await.expect("count");
    assert_eq!(count, 1);

    let deleted = db
        .user()
        .delete(UserWhereUniqueInput::id(alice.id))
        .exec()
        .await
        .expect("delete");
    assert_eq!(deleted.id, alice.id);
    assert_eq!(db.user().count().exec().await.unwrap(), 0);
}

#[tokio::test]
async fn includes_relations_in_both_directions() {
    let db = database().await;
    let alice = db
        .user()
        .create(UserCreateInput {
            email: "alice@example.com".into(),
            ..Default::default()
        })
        .exec()
        .await
        .expect("user");
    db.post()
        .create(PostCreateInput {
            title: "Hello".into(),
            body: Some("World".into()),
            author_id: alice.id,
            ..Default::default()
        })
        .exec()
        .await
        .expect("post");

    let users = db
        .user()
        .find_many()
        .include(UserInclude::posts())
        .exec()
        .await
        .expect("users");
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].posts.as_ref().unwrap().len(), 1);
    assert_eq!(users[0].posts.as_ref().unwrap()[0].title, "Hello");

    let posts = db
        .post()
        .find_many()
        .include(PostInclude::author())
        .exec()
        .await
        .expect("posts");
    assert_eq!(posts.len(), 1);
    assert_eq!(
        posts[0].author.as_ref().map(|user| user.email.as_str()),
        Some("alice@example.com")
    );
}

#[tokio::test]
async fn filters_sort_and_paginate() {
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
    db.user()
        .create(UserCreateInput {
            email: "nameless@example.com".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();

    let starts = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            name: Some(StringFilter::starts_with("Al")),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(starts.len(), 1);

    let insensitive = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            name: Some(StringFilter::contains("ali").insensitive()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(insensitive.len(), 1);

    let nulls = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            name: Some(StringFilter::is_null(true)),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(nulls.len(), 1);

    let ordered = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            name: Some(StringFilter {
                not: None,
                equals: None,
                in_: None,
                not_in: None,
                lt: None,
                lte: None,
                gt: None,
                gte: None,
                contains: None,
                starts_with: None,
                ends_with: None,
                mode: None,
                is_null: Some(false),
            }),
            ..Default::default()
        })
        .order_by(UserOrderByInput::name(SortOrder::Asc))
        .take(2)
        .exec()
        .await
        .unwrap();
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].name.as_deref(), Some("Alice"));
    assert_eq!(ordered[1].name.as_deref(), Some("Bob"));

    let skipped = db
        .user()
        .find_many()
        .order_by(UserOrderByInput::id(SortOrder::Asc))
        .skip(2)
        .take(2)
        .exec()
        .await
        .unwrap();
    assert_eq!(skipped.len(), 2);
}

#[tokio::test]
async fn logical_and_or_not() {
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

    let or = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            or: Some(vec![
                UserWhereInput {
                    email: Some(StringFilter::equals("user0@example.com")),
                    ..Default::default()
                },
                UserWhereInput {
                    email: Some(StringFilter::equals("user2@example.com")),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(or.len(), 2);

    let and = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            and: Some(vec![
                UserWhereInput {
                    email: Some(StringFilter::starts_with("user")),
                    ..Default::default()
                },
                UserWhereInput {
                    name: Some(StringFilter::equals("Bob")),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(and.len(), 1);
    assert_eq!(and[0].name.as_deref(), Some("Bob"));

    let not = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            not: Some(vec![UserWhereInput {
                name: Some(StringFilter::equals("Bob")),
                ..Default::default()
            }]),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(not.len(), 2);
    assert!(not.iter().all(|user| user.name.as_deref() != Some("Bob")));

    let empty_or = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            or: Some(Vec::new()),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert!(empty_or.is_empty());

    let nested = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            or: Some(vec![
                UserWhereInput {
                    and: Some(vec![
                        UserWhereInput {
                            email: Some(StringFilter::starts_with("user")),
                            ..Default::default()
                        },
                        UserWhereInput {
                            name: Some(StringFilter::equals("Alice")),
                            ..Default::default()
                        },
                    ]),
                    ..Default::default()
                },
                UserWhereInput {
                    name: Some(StringFilter::equals("Carol")),
                    ..Default::default()
                },
            ]),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(nested.len(), 2);
}

#[tokio::test]
async fn relation_filters_work() {
    let db = database().await;
    let alice = db
        .user()
        .create(UserCreateInput {
            email: "alice@example.com".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let bob = db
        .user()
        .create(UserCreateInput {
            email: "bob@example.com".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.post()
        .create(PostCreateInput {
            title: "Published".into(),
            published: Some(true),
            author_id: alice.id,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.post()
        .create(PostCreateInput {
            title: "Draft".into(),
            published: Some(false),
            author_id: bob.id,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();

    let some = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            posts: Some(ListRelationFilter {
                some: Some(Box::new(PostWhereInput {
                    published: Some(true.into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(some.len(), 1);
    assert_eq!(some[0].email, "alice@example.com");

    let none = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            posts: Some(ListRelationFilter {
                none: Some(Box::new(PostWhereInput {
                    published: Some(true.into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(none.len(), 1);
    assert_eq!(none[0].email, "bob@example.com");

    let every = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            posts: Some(ListRelationFilter {
                every: Some(Box::new(PostWhereInput {
                    published: Some(true.into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        })
        .order_by(UserOrderByInput::id(SortOrder::Asc))
        .exec()
        .await
        .unwrap();
    assert_eq!(every.len(), 1);
    assert_eq!(every[0].email, "alice@example.com");
}

#[tokio::test]
async fn transactions_commit_and_rollback() {
    let db = database().await;
    db.transaction(|tx| async move {
        tx.user()
            .create(UserCreateInput {
                email: "committed@example.com".into(),
                ..Default::default()
            })
            .exec()
            .await?;
        Ok(())
    })
    .await
    .expect("commit");
    assert_eq!(db.user().count().exec().await.unwrap(), 1);

    let result: rusma::Result<()> = db
        .transaction(|tx| async move {
            tx.user()
                .create(UserCreateInput {
                    email: "rolled-back@example.com".into(),
                    ..Default::default()
                })
                .exec()
                .await?;
            Err(rusma::Error::InvalidQuery("rollback".into()))
        })
        .await;
    assert!(result.is_err());
    let emails: Vec<String> = db
        .query_raw("SELECT \"email\" FROM \"User\" ORDER BY \"id\"")
        .fetch_all::<(String,)>()
        .await
        .unwrap()
        .into_iter()
        .map(|(email,)| email)
        .collect();
    assert_eq!(emails, vec!["committed@example.com"]);
}

#[tokio::test]
async fn upsert_and_many_operations() {
    let db = database().await;
    db.user()
        .create_many(vec![
            UserCreateInput {
                email: "a@example.com".into(),
                ..Default::default()
            },
            UserCreateInput {
                email: "b@example.com".into(),
                ..Default::default()
            },
        ])
        .exec()
        .await
        .unwrap();
    let updated = db
        .user()
        .update_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::ends_with("@example.com")),
            ..Default::default()
        })
        .data(UserUpdateInput {
            name: Some(Some("Bulk".into())),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(updated, 2);

    let upserted = db
        .user()
        .upsert(
            UserWhereUniqueInput::email("a@example.com"),
            UserCreateInput {
                email: "a@example.com".into(),
                name: Some("New".into()),
                ..Default::default()
            },
            UserUpdateInput {
                name: Some(Some("Existing".into())),
                ..Default::default()
            },
        )
        .exec()
        .await
        .unwrap();
    assert_eq!(upserted.name.as_deref(), Some("Existing"));

    let deleted = db
        .user()
        .delete_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::equals("b@example.com")),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    assert_eq!(deleted, 1);

    let first = db
        .user()
        .find_first()
        .order_by(UserOrderByInput::id(SortOrder::Asc))
        .exec()
        .await
        .unwrap();
    assert_eq!(first.map(|user| user.email), Some("a@example.com".into()));
}

#[tokio::test]
async fn composite_unique_and_mapped_columns() {
    let db = database().await;
    let membership = db
        .membership()
        .create(MembershipCreateInput {
            user_id: 10,
            group_id: 20,
            role: "admin".into(),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create membership");
    assert_eq!(membership.user_id, 10);
    assert_eq!(membership.group_id, 20);

    let found = db
        .membership()
        .find_unique(MembershipWhereUniqueInput::user_id_group_id(10, 20))
        .exec()
        .await
        .expect("find membership")
        .expect("membership");
    assert_eq!(found.role, "admin");

    let upserted = db
        .membership()
        .upsert(
            MembershipWhereUniqueInput::user_id_group_id(10, 20),
            MembershipCreateInput {
                user_id: 10,
                group_id: 20,
                role: "member".into(),
                ..Default::default()
            },
            MembershipUpdateInput {
                role: Some("owner".into()),
                ..Default::default()
            },
        )
        .exec()
        .await
        .expect("upsert membership");
    assert_eq!(upserted.role, "owner");
    assert_eq!(db.membership().count().exec().await.unwrap(), 1);
}

#[tokio::test]
async fn quoted_identifiers_from_the_schema_are_escaped() {
    let db = database().await;
    let weird = db
        .weird()
        .create(WeirdCreateInput {
            value: "still here".into(),
            ..Default::default()
        })
        .exec()
        .await
        .expect("create weird row");
    assert_eq!(weird.value, "still here");
    let rows = db
        .weird()
        .find_many()
        .where_(WeirdWhereInput {
            value: Some(StringFilter::equals("still here")),
            ..Default::default()
        })
        .exec()
        .await
        .expect("find weird row");
    assert_eq!(rows.len(), 1);
    // The malicious column name did not drop the User table.
    assert_eq!(db.user().count().exec().await.unwrap(), 0);
}

#[tokio::test]
async fn dedicated_connection_reuses_one_checkout() {
    let db = database().await;
    let user = db
        .user()
        .create(UserCreateInput {
            email: "held@example.com".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    let held = db.connection().await.expect("hold connection");
    for _ in 0..100 {
        let found = held
            .user()
            .find_unique(UserWhereUniqueInput::id(user.id))
            .exec()
            .await
            .expect("held query")
            .expect("row");
        assert_eq!(found.id, user.id);
    }
    drop(held);
    assert_eq!(db.user().count().exec().await.unwrap(), 1);
}

#[tokio::test]
async fn cascade_delete_removes_posts() {
    let db = database().await;
    let user = db
        .user()
        .create(UserCreateInput {
            email: "cascade@example.com".into(),
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.post()
        .create(PostCreateInput {
            title: "Cascade".into(),
            author_id: user.id,
            ..Default::default()
        })
        .exec()
        .await
        .unwrap();
    db.user()
        .delete(UserWhereUniqueInput::id(user.id))
        .exec()
        .await
        .unwrap();
    assert_eq!(db.post().count().exec().await.unwrap(), 0);
}
