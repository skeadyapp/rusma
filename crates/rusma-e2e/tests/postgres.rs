//! PostgreSQL integration tests. Run with:
//!
//! ```text
//! RUSMA_TEST_PG_URL=postgresql://postgres:postgres@localhost:5432/rusma cargo test -p rusma-e2e --test postgres
//! ```

use rusma::{ListRelationFilter, SortOrder, StringFilter};
use rusma_e2e::generated::*;
use rusma_e2e::generated_pg as pg;

async fn connect() -> Option<Client> {
    let url = std::env::var("RUSMA_TEST_PG_URL").ok()?;
    Some(Client::new(&url).await.expect("connect postgres"))
}

async fn reset(db: &Client) {
    for statement in [
        "DROP TABLE IF EXISTS \"Post\"",
        "DROP TABLE IF EXISTS \"memberships\"",
        "DROP TABLE IF EXISTS \"User\"",
        "CREATE TABLE \"User\" (\"id\" SERIAL PRIMARY KEY, \"email\" TEXT NOT NULL UNIQUE, \"name\" TEXT, \"createdAt\" TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP)",
        "CREATE TABLE \"Post\" (\"id\" SERIAL PRIMARY KEY, \"title\" TEXT NOT NULL, \"body\" TEXT, \"published\" BOOLEAN NOT NULL DEFAULT false, \"authorId\" INTEGER NOT NULL REFERENCES \"User\"(\"id\") ON DELETE CASCADE)",
        "CREATE INDEX \"Post_authorId_idx\" ON \"Post\"(\"authorId\")",
        "CREATE TABLE \"memberships\" (\"id\" SERIAL PRIMARY KEY, \"user_id\" INTEGER NOT NULL, \"group_id\" INTEGER NOT NULL, \"role\" TEXT NOT NULL, UNIQUE (\"user_id\", \"group_id\"))",
    ] {
        db.execute_raw(statement).await.expect(statement);
    }
}

#[tokio::test]
async fn postgres_crud_relations_transactions_and_injection() {
    let Some(db) = connect().await else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    reset(&db).await;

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
    let post = db
        .post()
        .create(PostCreateInput {
            title: "Hello".into(),
            body: Some("World".into()),
            author_id: alice.id,
            ..Default::default()
        })
        .exec()
        .await
        .expect("create post");
    assert!(!post.published);

    let users = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::contains("alice")),
            ..Default::default()
        })
        .include(UserInclude::posts())
        .order_by(UserOrderByInput::id(SortOrder::Asc))
        .exec()
        .await
        .expect("find users");
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].posts.as_ref().unwrap().len(), 1);

    let relation = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            posts: Some(ListRelationFilter {
                some: Some(Box::new(PostWhereInput {
                    published: Some(false.into()),
                    ..Default::default()
                })),
                ..Default::default()
            }),
            ..Default::default()
        })
        .exec()
        .await
        .expect("relation filter");
    assert_eq!(relation.len(), 1);

    let membership = db
        .membership()
        .create(MembershipCreateInput {
            user_id: 1,
            group_id: 2,
            role: "admin".into(),
            ..Default::default()
        })
        .exec()
        .await
        .expect("membership");
    assert_eq!(membership.group_id, 2);
    let found = db
        .membership()
        .find_unique(MembershipWhereUniqueInput::user_id_group_id(1, 2))
        .exec()
        .await
        .expect("find membership");
    assert!(found.is_some());

    let payload = "' OR 1=1 --";
    let injected = db
        .user()
        .find_many()
        .where_(UserWhereInput {
            email: Some(StringFilter::equals(payload)),
            ..Default::default()
        })
        .exec()
        .await
        .expect("injection query");
    assert!(injected.is_empty());
    assert_eq!(db.user().count().exec().await.unwrap(), 1);

    let result: rusma::Result<()> = db
        .transaction(|tx| async move {
            tx.user()
                .create(UserCreateInput {
                    email: "rollback@example.com".into(),
                    ..Default::default()
                })
                .exec()
                .await?;
            Err(rusma::Error::InvalidQuery("rollback".into()))
        })
        .await;
    assert!(result.is_err());
    assert_eq!(db.user().count().exec().await.unwrap(), 1);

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
    assert_eq!(db.user().count().exec().await.unwrap(), 2);
}

#[tokio::test]
async fn postgres_arrays_uuid_and_enum() {
    let Some(url) = std::env::var("RUSMA_TEST_PG_URL").ok() else {
        eprintln!("skipping: RUSMA_TEST_PG_URL is not set");
        return;
    };
    let db = pg::Client::new(&url).await.expect("connect postgres");
    db.execute_raw("DROP TABLE IF EXISTS \"Document\"")
        .await
        .unwrap();
    db.execute_raw(
        r#"CREATE TABLE "Document" (
            "id" UUID PRIMARY KEY,
            "title" TEXT NOT NULL,
            "tags" TEXT[] NOT NULL,
            "scores" INTEGER[] NOT NULL,
            "flags" BOOLEAN[] NOT NULL,
            "role" TEXT NOT NULL DEFAULT 'USER',
            "createdAt" TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
        )"#,
    )
    .await
    .unwrap();

    let document = db
        .document()
        .create(pg::DocumentCreateInput {
            title: "Rusma".into(),
            tags: vec!["rust".into(), "orm".into()],
            scores: vec![10, 20],
            flags: vec![true, false],
            ..Default::default()
        })
        .exec()
        .await
        .expect("create document");
    assert_eq!(document.tags, vec!["rust".to_string(), "orm".to_string()]);
    assert_eq!(document.scores, vec![10, 20]);
    assert_eq!(document.flags, vec![true, false]);
    assert_eq!(document.role, pg::Role::USER);

    let found = db
        .document()
        .find_unique(pg::DocumentWhereUniqueInput::id(document.id))
        .exec()
        .await
        .expect("find document")
        .expect("document");
    assert_eq!(found.title, "Rusma");

    let exact = db
        .document()
        .find_many()
        .where_(pg::DocumentWhereInput {
            tags: Some(vec!["rust".to_string(), "orm".to_string()].into()),
            ..Default::default()
        })
        .exec()
        .await
        .expect("array filter");
    assert_eq!(exact.len(), 1);

    let updated = db
        .document()
        .update(pg::DocumentWhereUniqueInput::id(document.id))
        .data(pg::DocumentUpdateInput {
            tags: Some(vec!["database".into()]),
            ..Default::default()
        })
        .exec()
        .await
        .expect("update document");
    assert_eq!(updated.tags, vec!["database".to_string()]);
}
